//! The scan lane's own rules: one peer is one row unless the caller asked for every advertisement,
//! and the predicates decide before any identity is allocated.

use super::*;
use crate::link::{ClientId, Link, LinkPhase};
use crate::mapper::uuid;
use bleng_core::{CommandId, PeripheralId, ScanOptions, ScanSessionId, ServiceData};

fn observation<'a>(identity: &'a str) -> ScanObservation<'a> {
    ScanObservation {
        identity,
        local_name: Some("Sensor-A"),
        service_uuids: &[],
        manufacturer_data: &[],
        service_data: &[],
        rssi: Some(-40),
        connectable: Some(true),
    }
}

fn scanning(allow_duplicates: bool) -> State {
    let mut state = State {
        scan_client: Some(ClientId(1)),
        ..State::default()
    };
    state.scans.start(
        ScanSessionId { value: 1 },
        ScanOptions {
            allow_duplicates,
            ..ScanOptions::default()
        },
    );
    state
}

#[test]
fn a_repeat_is_collapsed_into_one_row_by_default() {
    let mut state = scanning(false);
    assert!(scan_event(&mut state, ClientId(2), &observation("AA:BB")).is_none());
    assert!(state.known_peripheral("AA:BB").is_none());
    assert!(scan_event(&mut state, ClientId(1), &observation("AA:BB")).is_some());
    assert!(scan_event(&mut state, ClientId(1), &observation("AA:BB")).is_none());
    assert!(scan_event(&mut state, ClientId(1), &observation("CC:DD")).is_some());
}

#[test]
fn every_advertisement_is_reported_when_duplicates_are_allowed() {
    let mut state = scanning(true);
    assert!(scan_event(&mut state, ClientId(1), &observation("AA:BB")).is_some());
    assert!(scan_event(&mut state, ClientId(1), &observation("AA:BB")).is_some());
}

#[test]
fn a_filtered_advertisement_does_not_claim_the_peer() {
    let mut state = State {
        scan_client: Some(ClientId(1)),
        ..State::default()
    };
    state.scans.start(
        ScanSessionId { value: 1 },
        ScanOptions {
            min_rssi: Some(-50),
            ..ScanOptions::default()
        },
    );
    let mut weak = observation("AA:BB");
    weak.rssi = Some(-60);
    assert!(scan_event(&mut state, ClientId(1), &weak).is_none());
    let mut strong = observation("AA:BB");
    strong.rssi = Some(-30);
    assert!(scan_event(&mut state, ClientId(1), &strong).is_some());
}

#[test]
fn disposal_detaches_only_this_owners_clients_once_in_every_link_phase() {
    let mut owner = State::default();
    let mut replacement = State::default();
    let mut owned = Vec::new();
    for (id, phase) in [
        (1, LinkPhase::Connecting),
        (2, LinkPhase::Connected),
        (
            3,
            LinkPhase::Disconnecting {
                command: CommandId { value: 99 },
                pending_connect: false,
            },
        ),
    ] {
        let client = ClientId::allocate().unwrap();
        let mut link = Link::new(
            client,
            PeripheralId { value: id },
            CommandId { value: id },
            String::new(),
        );
        link.phase = phase;
        owner.insert_link(id, link);
        owned.push(client);
    }
    let other = ClientId::allocate().unwrap();
    replacement.insert_link(
        1,
        Link::new(
            other,
            PeripheralId { value: 1 },
            CommandId { value: 1 },
            String::new(),
        ),
    );

    let cleanup = owner.take_disposal().unwrap();
    assert_eq!(cleanup.clients.len(), owned.len());
    assert!(cleanup.bond_pins.is_empty());
    for client in owned {
        assert!(cleanup.clients.contains(&client));
        assert_eq!(owner.connection_for(client), None);
        assert_eq!(replacement.connection_for(client), None);
    }
    assert_eq!(replacement.connection_for(other), Some(1));
    assert!(owner.take_disposal().is_none());
}

#[test]
fn disposal_collects_all_pending_bond_tokens() {
    use crate::bond::{BondRequestKind, PendingBond};
    use bleng_backend_kit::timer::WatchdogSlot;

    let mut state = State::default();
    state.pending_bonds.insert(
        "AA:BB:CC:DD:EE:01".to_owned(),
        PendingBond {
            command: CommandId { value: 1 },
            connection: 10,
            kind: BondRequestKind::Create,
            pin_token: 42,
            watchdog: WatchdogSlot::default(),
        },
    );
    state.pending_bonds.insert(
        "AA:BB:CC:DD:EE:02".to_owned(),
        PendingBond {
            command: CommandId { value: 2 },
            connection: 11,
            kind: BondRequestKind::Remove,
            pin_token: 43,
            watchdog: WatchdogSlot::default(),
        },
    );
    let mut cleanup = state.take_disposal().unwrap();
    cleanup.bond_pins.sort();
    assert_eq!(
        cleanup.bond_pins,
        vec![
            ("AA:BB:CC:DD:EE:01".to_owned(), 42),
            ("AA:BB:CC:DD:EE:02".to_owned(), 43),
        ]
    );
    assert!(state.pending_bonds.is_empty());
}

#[test]
fn no_scan_means_no_observation() {
    let mut state = State::default();
    assert!(scan_event(&mut state, ClientId(1), &observation("AA:BB")).is_none());
}

#[test]
fn the_observation_carries_what_the_seam_forwarded() {
    let mut state = scanning(false);
    let services = vec!["0000fd60-0000-4000-8000-000000000000".to_owned()];
    let manufacturer = [bleng_core::ManufacturerData {
        company_id: 0x004c,
        payload: vec![0x10, 0x20],
    }];
    let service_data = [ServiceData {
        service_uuid: uuid("fe00"),
        payload: vec![0xb1, 0xeb],
    }];
    let observation = ScanObservation {
        identity: "AA:BB",
        local_name: Some("Sensor-A"),
        service_uuids: &services,
        manufacturer_data: &manufacturer,
        service_data: &service_data,
        rssi: Some(-42),
        connectable: Some(false),
    };
    let Some(BleEvent::AdvertisementObserved { advertisement }) =
        scan_event(&mut state, ClientId(1), &observation)
    else {
        panic!("the advertisement is reported");
    };
    assert_eq!(advertisement.rssi, Some(-42));
    assert_eq!(advertisement.connectable, Some(false));
    assert_eq!(advertisement.local_name.as_deref(), Some("Sensor-A"));
    assert_eq!(
        advertisement.advertised_services[0].value,
        "0000fd60-0000-4000-8000-000000000000"
    );
    assert_eq!(advertisement.manufacturer_data.len(), 1);
    assert_eq!(advertisement.manufacturer_data[0].company_id, 0x004c);
    assert_eq!(advertisement.service_data.len(), 1);
    assert_eq!(
        advertisement.service_data[0].service_uuid.value,
        "0000fe00-0000-1000-8000-00805f9b34fb"
    );
    assert_eq!(advertisement.service_data[0].payload, vec![0xb1, 0xeb]);
}
