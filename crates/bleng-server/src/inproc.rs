//! In-process carrier: the daemon's whole session over a memory pipe.
//!
//! Hosts that carry the protocol themselves — the Tauri plugin — use this instead of a
//! socket. The dispatch, leases, notifications and teardown are the same code
//! `bleng-desktop serve` runs; this module only swaps the pipe for a file descriptor. It is
//! not a second implementation of anything.

use std::sync::Arc;
use std::time::Duration;

use bleng_host::{HostError, ResourceSnapshot};
use bleng_protocol::{ClientRequest, ServerFrame};

use crate::frame::{ClientCodec, FrameError};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_util::codec::Framed;

use crate::serve::{Daemon, OwnerSource, ServeError, ServeOptions};

/// Room for several maximum-size frames; a write blocks when the pipe is full.
const PIPE_BYTES: usize = 256 * 1024;
const REQUEST_QUEUE: usize = 32;
const FRAME_QUEUE: usize = 256;

/// One client session over an in-process pipe.
///
/// Split it into the client side (send requests, pump frames) and an
/// [`InProcessGuard`], which releases the owner and reports resource-zero.
pub struct InProcessSession {
    requests: mpsc::Sender<ClientRequest>,
    frames: Option<mpsc::Receiver<Result<ServerFrame, FrameError>>>,
    host: Arc<Daemon>,
    pumps: Vec<tokio::task::JoinHandle<()>>,
}

impl InProcessSession {
    /// Assembles one BLE owner and serves a single in-process client.
    pub async fn start(source: OwnerSource, options: ServeOptions) -> Result<Self, ServeError> {
        let daemon = Daemon::new(source, options).await?;
        let (client, server) = tokio::io::duplex(PIPE_BYTES);

        tokio::spawn({
            let daemon = Arc::clone(&daemon);
            async move {
                if let Err(error) = daemon.serve_stream(server).await {
                    eprintln!("bleng: the in-process session ended: {error}");
                }
            }
        });

        let (mut sink, mut stream) = Framed::new(client, ClientCodec::new()).split();

        let (requests, mut request_rx) = mpsc::channel(REQUEST_QUEUE);
        let writer = tokio::spawn(async move {
            while let Some(request) = request_rx.recv().await {
                if sink.send(request).await.is_err() {
                    break;
                }
            }
        });

        let (frame_tx, frame_rx) = mpsc::channel(FRAME_QUEUE);
        let reader = tokio::spawn(async move {
            while let Some(item) = stream.next().await {
                let failed = item.is_err();
                if frame_tx.send(item).await.is_err() || failed {
                    break;
                }
            }
        });

        Ok(Self {
            requests,
            frames: Some(frame_rx),
            host: daemon,
            pumps: vec![writer, reader],
        })
    }

    /// Splits the client side from the lifecycle. Call once.
    pub fn split(
        mut self,
    ) -> (
        mpsc::Sender<ClientRequest>,
        mpsc::Receiver<Result<ServerFrame, FrameError>>,
        InProcessGuard,
    ) {
        let frames = self
            .frames
            .take()
            .expect("InProcessSession::split is called once");
        (
            self.requests.clone(),
            frames,
            InProcessGuard {
                host: self.host,
                requests: self.requests,
                pumps: std::mem::take(&mut self.pumps),
            },
        )
    }
}

/// Owns the assembled host. Shutting it down releases the owner and validates that
/// native resources reached zero.
pub struct InProcessGuard {
    host: Arc<Daemon>,
    requests: mpsc::Sender<ClientRequest>,
    pumps: Vec<tokio::task::JoinHandle<()>>,
}

impl InProcessGuard {
    pub async fn shutdown(mut self) -> Result<ResourceSnapshot, HostError> {
        // `quit` releases the lease immediately instead of leaving it in grace. It is
        // queued, so give the writer a bounded moment to put it on the pipe before the
        // pumps stop; the owner shutdown below is what actually matters.
        let _ = self.requests.send(ClientRequest::Quit).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        for pump in self.pumps.drain(..) {
            pump.abort();
        }
        self.host.shutdown_host().await
    }
}

#[cfg(test)]
#[path = "inproc_tests.rs"]
mod tests;
