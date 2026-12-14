//! Shutdown must be prompt even when a watchdog timer is still scheduled.
//!
//! This test never touches the radio: it assembles and disposes the backend without `initialize`.
//! It guards the timer-thread join, which is otherwise only exercised by a real RF run.

#![cfg(target_vendor = "apple")]

use std::sync::Arc;
use std::time::{Duration, Instant};

use bleng_backend_apple::AppleBackend;
use bleng_core::{BackendGate, BleEvent, BleEventSink, EventSinkError};

struct NullSink;

impl BleEventSink for NullSink {
    fn on_event(&self, _event: BleEvent) -> Result<(), EventSinkError> {
        Ok(())
    }
}

#[test]
fn dispose_returns_without_a_radio() {
    let backend = AppleBackend::with_io_timeout(Duration::from_secs(60))
        .expect("the process must not already own a backend");
    let gate =
        BackendGate::new(Arc::new(backend), Arc::new(NullSink)).expect("assemble the backend gate");
    let started = Instant::now();
    gate.dispose().expect("dispose");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "dispose blocked on the watchdog thread"
    );
}
