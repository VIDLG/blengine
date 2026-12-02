//! A real-controller smoke test for the Rust Apple backend.
//!
//! It is ignored by default because it needs the Mac's Bluetooth controller and a one-time
//! human-granted privacy permission for the test binary. It assembles the canonical engine around
//! [`blehub_apple::AppleBackend`], waits for the adapter snapshot, and — only if the radio is on —
//! scans for advertisements for a few seconds.
//!
//! Run it with `pixi run just apple rust-backend-smoke`.

#![cfg(target_vendor = "apple")]

use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use blehub::{
    AdapterState, BleEvent, BleEventSink, BleHub, CommandId, EventSinkError, InitializeCommand,
    ScanOptions, ScanSessionId, StartScanCommand, StopScanCommand,
};
use blehub_apple::AppleBackend;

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

#[test]
#[ignore = "needs the Mac Bluetooth controller and a human-granted privacy permission"]
fn scans_real_advertisements() {
    let (sender, receiver) = mpsc::channel();
    let backend = AppleBackend::new().expect("the process must not already own a backend");
    let hub = BleHub::new(
        Arc::new(backend),
        Arc::new(ChannelSink {
            sender: Mutex::new(sender),
        }),
    )
    .expect("assemble the canonical hub around the Rust Apple backend");

    hub.initialize(InitializeCommand {
        command_id: CommandId { value: 1 },
    })
    .expect("initialize is accepted");

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut snapshot = None;
    while Instant::now() < deadline {
        match receiver.recv_timeout(Duration::from_millis(500)) {
            Ok(BleEvent::AdapterSnapshotChanged {
                snapshot: value, ..
            }) => {
                snapshot = Some(value);
                break;
            }
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let snapshot = snapshot.expect("CoreBluetooth never reported an adapter snapshot");
    println!(
        "adapter={:?} scan_authorization={:?}",
        snapshot.state, snapshot.scan_authorization
    );

    if snapshot.state != AdapterState::PoweredOn {
        hub.dispose().expect("dispose");
        panic!("the Bluetooth adapter is not powered on; grant the test binary Bluetooth access");
    }

    hub.start_scan(StartScanCommand {
        command_id: CommandId { value: 2 },
        scan_session_id: ScanSessionId { value: 3 },
        options: ScanOptions::default(),
    })
    .expect("start scan is accepted");

    let scan_deadline = Instant::now() + Duration::from_secs(5);
    let mut advertisements = 0usize;
    let mut first_rssi = None;
    let mut named = std::collections::BTreeSet::new();
    while Instant::now() < scan_deadline {
        match receiver.recv_timeout(Duration::from_millis(200)) {
            Ok(BleEvent::AdvertisementObserved { advertisement }) => {
                if advertisements == 0 {
                    first_rssi = advertisement.rssi;
                    println!(
                        "first advertisement: name={:?} services={} rssi={:?}",
                        advertisement.local_name,
                        advertisement.advertised_services.len(),
                        advertisement.rssi
                    );
                }
                if let Some(name) = advertisement.local_name {
                    named.insert(name);
                }
                advertisements += 1;
            }
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    println!(
        "named peers: {:?}",
        named.iter().take(20).collect::<Vec<_>>()
    );

    hub.stop_scan(StopScanCommand {
        command_id: CommandId { value: 4 },
        scan_session_id: ScanSessionId { value: 3 },
    })
    .expect("stop scan is accepted");
    hub.dispose().expect("dispose");

    println!("advertisements={advertisements} first_rssi={first_rssi:?}");
    assert!(
        advertisements > 0,
        "no advertisements were observed; check the radio and any active scan filters"
    );
}
