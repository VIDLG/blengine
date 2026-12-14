//! A real-controller smoke test for the Rust Apple backend.
//!
//! It is ignored by default because it needs the Mac's Bluetooth controller and a one-time
//! human-granted privacy permission for the test binary. It assembles the canonical engine around
//! [`bleng_backend_apple::AppleBackend`], waits for the adapter snapshot, and — only if the radio is on —
//! scans for advertisements for a few seconds.
//!
//! Run it with `pixi run cargo test -p bleng-backend-apple --test rf_scan -- --ignored --nocapture`.

#![cfg(target_vendor = "apple")]

mod common;

use std::sync::mpsc;
use std::time::{Duration, Instant};

use bleng_backend_apple::AppleBackend;
use bleng_core::{
    AdapterState, BleEvent, CommandId, InitializeCommand, ScanOptions, ScanSessionId,
    StartScanCommand, StopScanCommand,
};

#[test]
#[ignore = "needs the Mac Bluetooth controller and a human-granted privacy permission"]
fn scans_real_advertisements() {
    let backend = AppleBackend::new().expect("the process must not already own a backend");
    let (gate, events) = common::assemble(backend);

    gate.dispatch(InitializeCommand {
        command_id: CommandId { value: 1 },
    })
    .expect("initialize is accepted");

    let snapshot = events
        .wait(Duration::from_secs(20), |event| {
            matches!(event, BleEvent::AdapterSnapshotChanged { .. })
        })
        .expect("CoreBluetooth never reported an adapter snapshot");
    let BleEvent::AdapterSnapshotChanged { snapshot, .. } = snapshot else {
        unreachable!()
    };
    println!(
        "adapter={:?} scan_authorization={:?}",
        snapshot.state, snapshot.scan_authorization
    );

    if snapshot.state != AdapterState::PoweredOn {
        gate.dispose().expect("dispose");
        panic!("the Bluetooth adapter is not powered on; grant the test binary Bluetooth access");
    }

    gate.dispatch(StartScanCommand {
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
        match events.recv_timeout(Duration::from_millis(200)) {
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

    gate.dispatch(StopScanCommand {
        command_id: CommandId { value: 4 },
        scan_session_id: ScanSessionId { value: 3 },
    })
    .expect("stop scan is accepted");
    gate.dispose().expect("dispose");

    println!("advertisements={advertisements} first_rssi={first_rssi:?}");
    assert!(
        advertisements > 0,
        "no advertisements were observed; check the radio and any active scan filters"
    );
}
