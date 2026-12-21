//! Shared channel sink and event-waiting harness for Apple real-radio integration tests.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use bleng_backend_apple::AppleBackend;
use bleng_core::{BackendGate, BleEvent, BleEventSink, EventSinkError};

pub const FIXTURE_SERVICES: [&str; 2] = [
    "fd600000-0000-4000-8000-000000000000",
    "fd700000-0000-4000-8000-000000000000",
];
pub const NAME_PREFIX: &str = "RF-Test";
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
    let gate = BackendGate::new(
        Arc::new(backend),
        Arc::new(ChannelSink {
            sender: Mutex::new(sender),
        }),
    )
    .expect("assemble the Apple backend gate");
    (gate, Events { receiver })
}

pub fn publish(directory: &Path, name: &str, session: &str) {
    let temporary = directory.join(format!("{name}.tmp"));
    std::fs::write(&temporary, session).expect("write handoff");
    std::fs::rename(temporary, directory.join(name)).expect("publish handoff");
}

pub fn wait_for_marker(directory: &Path, name: &str, session: &str, timeout: Duration) {
    let path = directory.join(name);
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if path.is_file() {
            assert_eq!(
                std::fs::read_to_string(&path).expect("read handoff"),
                session
            );
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!(
        "the fixture never published {} in {}",
        name,
        directory.display()
    );
}

pub fn coordination_directory(recipe_hint: &str) -> PathBuf {
    let path = std::env::var("BLENG_RF_COORDINATION").unwrap_or_else(|_| {
        panic!(
            "BLENG_RF_COORDINATION must name the fixture coordination directory; \
             run `{recipe_hint}`"
        )
    });
    PathBuf::from(path)
}
