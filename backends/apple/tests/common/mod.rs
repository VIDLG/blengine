//! Shared channel sink and event-waiting harness for Apple real-radio integration tests.

#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use bleng_backend_apple::AppleBackend;
use bleng_core::{BackendGate, BleEvent, BleEventSink, EventSinkError};

pub const FIXTURE_SERVICES: [&str; 2] = [
    "fd600000-0000-4000-8000-000000000000",
    "fd700000-0000-4000-8000-000000000000",
];
pub const NAME_PREFIX: &str = "BleHubMultiRf";
pub const READ_ONLY_UUID: &str = "fff30000-0000-4000-8000-000000000000";
pub const READ_WRITE_UUID: &str = "fff10000-0000-4000-8000-000000000000";
pub const UPDATES_UUID: &str = "fff20000-0000-4000-8000-000000000000";

struct ChannelSink {
    sender: Mutex<mpsc::Sender<BleEvent>>,
}

impl BleEventSink for ChannelSink {
    fn on_event(&self, event: BleEvent) -> Result<(), EventSinkError> {
        let _ = self
            .sender
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .send(event);
        Ok(())
    }
}

pub struct Events {
    receiver: mpsc::Receiver<BleEvent>,
}

impl Events {
    pub fn wait(
        &self,
        timeout: Duration,
        mut predicate: impl FnMut(&BleEvent) -> bool,
    ) -> Option<BleEvent> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            match self.receiver.recv_timeout(Duration::from_millis(200)) {
                Ok(event) => {
                    if predicate(&event) {
                        return Some(event);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
        None
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Result<BleEvent, mpsc::RecvTimeoutError> {
        self.receiver.recv_timeout(timeout)
    }
}

pub fn assemble(backend: AppleBackend) -> (Arc<BackendGate>, Events) {
    let (sender, receiver) = mpsc::channel();
    let hub = BackendGate::new(
        Arc::new(backend),
        Arc::new(ChannelSink {
            sender: Mutex::new(sender),
        }),
    )
    .expect("assemble the canonical hub around the Rust Apple backend");
    (hub, Events { receiver })
}

pub fn coordination_directory(recipe_hint: &str) -> PathBuf {
    let path = std::env::var("BLEHUB_NRF_COORDINATION").unwrap_or_else(|_| {
        panic!(
            "BLEHUB_NRF_COORDINATION must name the fixture coordination directory; \
             run `{recipe_hint}`"
        )
    });
    PathBuf::from(path)
}
