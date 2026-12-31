//! One byte-stream carrier. Keep the private server handle until checked shutdown,
//! including when handshaking or reading the first frame failed.

use std::time::Duration;

use bleng_server::{
    frame::ClientCodec,
    serve::{self, OwnerSource, ServeOptions},
};
use bleng_wire::{ClientRequest, PROTOCOL_VERSION, ServerFrame};
use futures_util::{SinkExt, StreamExt};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    task::JoinHandle,
    time::timeout,
};
use tokio_util::codec::Framed;

use crate::{ClientError, reject_error_frame};

trait Pipe: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Pipe for T {}

/// Transport for clients that must route unsolicited events alongside replies.
/// Call `handshake` once, then `send`/`receive`, and finally `close`.
pub struct Channel {
    wire: Framed<Box<dyn Pipe>, ClientCodec>,
    host: Option<JoinHandle<Result<(), serve::ServeError>>>,
}

impl Channel {
    pub fn from_stream(stream: impl AsyncRead + AsyncWrite + Send + Unpin + 'static) -> Self {
        Self {
            wire: Framed::new(Box::new(stream), ClientCodec::new()),
            host: None,
        }
    }

    #[cfg(unix)]
    pub async fn connect(path: &std::path::Path) -> Result<Self, ClientError> {
        Ok(Self::from_stream(
            tokio::net::UnixStream::connect(path).await?,
        ))
    }

    /// Same protocol and lease rules as the shared daemon, with no listening socket.
    pub fn private(backend: bleng::BackendChoice) -> Self {
        let (client, server) = tokio::io::duplex(bleng_wire::MAX_REQUEST_FRAME_BYTES);
        let options = ServeOptions {
            grace: Duration::ZERO,
            ..Default::default()
        };
        let mut channel = Self::from_stream(client);
        channel.host = Some(tokio::spawn(serve::serve_stream(
            OwnerSource::Production(backend),
            options,
            server,
        )));
        channel
    }

    pub(crate) fn is_private(&self) -> bool {
        self.host.is_some()
    }

    pub async fn handshake(&mut self) -> Result<ServerFrame, ClientError> {
        self.send(ClientRequest::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: None,
        })
        .await?;
        let frame = reject_error_frame(self.receive().await?)?;
        match &frame {
            ServerFrame::Hello {
                protocol_version: PROTOCOL_VERSION,
                connections,
                subscriptions,
                ..
            } if connections.is_empty() && subscriptions.is_empty() => Ok(frame),
            _ => Err(ClientError::Protocol(
                "expected a fresh compatible daemon hello".into(),
            )),
        }
    }

    pub async fn send(&mut self, request: ClientRequest) -> Result<(), ClientError> {
        self.wire
            .send(request)
            .await
            .map_err(|e| ClientError::Protocol(e.to_string()))
    }

    /// Returns all frames (including typed errors), without consuming observations on behalf of the caller.
    pub async fn receive(&mut self) -> Result<ServerFrame, ClientError> {
        self.wire
            .next()
            .await
            .ok_or_else(|| {
                ClientError::Protocol("the daemon closed the connection without answering".into())
            })?
            .map_err(|e| ClientError::Protocol(e.to_string()))
    }

    /// Quit even after local delivery overflow; avoid parking a live lease in grace.
    pub async fn close(mut self, budget: Duration) -> Result<(), ClientError> {
        let bye = timeout(budget, async {
            self.send(ClientRequest::Quit).await?;
            while !matches!(self.receive().await?, ServerFrame::Bye) {}
            Ok::<_, ClientError>(())
        })
        .await
        .unwrap_or(Err(ClientError::Timeout));
        drop(self.wire);
        if let Some(host) = self.host {
            match timeout(Duration::from_secs(15), host).await {
                Ok(Ok(Ok(()))) => Ok(()),
                Ok(Ok(Err(serve::ServeError::Provider(_)))) => Err(ClientError::BackendUnavailable),
                _ => Err(ClientError::CleanupUnconfirmed),
            }
        } else {
            bye
        }
    }
}
