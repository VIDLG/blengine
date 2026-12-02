//! Shutdown must be prompt even when a watchdog timer is still scheduled.
//!
//! This test never touches the radio: it assembles and disposes the backend without `initialize`.
//! It guards the timer-thread join, which is otherwise only exercised by a real RF run.

use std::sync::Arc;
use std::time::{Duration, Instant};

use blehub::{BleEvent, BleEventSink, BleHub, EventSinkError};
use blehub_apple::AppleBackend;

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
    let hub = BleHub::new(Arc::new(backend), Arc::new(NullSink)).expect("assemble the hub");
    let started = Instant::now();
    hub.dispose().expect("dispose");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "dispose blocked on the watchdog thread"
    );
}
