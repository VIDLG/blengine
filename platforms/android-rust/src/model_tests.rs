//! The scan lane's own rules: one peer is one row unless the caller asked for every advertisement,
//! and the predicates decide before any identity is allocated.

use super::*;
use crate::mapper::uuid;
use blehub::{ScanSessionId, ServiceData};

fn observation<'a>(identity: &'a str) -> ScanObservation<'a> {
    ScanObservation {
        identity,
        local_name: Some("BleHubMultiRfV2DKA"),
        service_uuids: &[],
        manufacturer_data: &[],
        service_data: &[],
        rssi: Some(-40),
        connectable: Some(true),
    }
}

fn scanning(allow_duplicates: bool) -> State {
    State {
        scan: Some(ScanSession::new(
            ScanSessionId { value: 1 },
            ScanOptions {
                allow_duplicates,
                ..ScanOptions::default()
            },
        )),
        ..State::default()
    }
}

#[test]
fn a_repeat_is_collapsed_into_one_row_by_default() {
    let mut state = scanning(false);
    assert!(scan_event(&mut state, &observation("AA:BB")).is_some());
    // The framework reports every advertisement it hears; the caller asked for peers.
    assert!(scan_event(&mut state, &observation("AA:BB")).is_none());
    // A different peer is its own row.
    assert!(scan_event(&mut state, &observation("CC:DD")).is_some());
}

#[test]
fn every_advertisement_is_reported_when_duplicates_are_allowed() {
    let mut state = scanning(true);
    assert!(scan_event(&mut state, &observation("AA:BB")).is_some());
    assert!(scan_event(&mut state, &observation("AA:BB")).is_some());
}

#[test]
fn a_filtered_advertisement_does_not_claim_the_peer() {
    let mut state = State {
        scan: Some(ScanSession::new(
            ScanSessionId { value: 1 },
            ScanOptions {
                min_rssi: Some(-50),
                ..ScanOptions::default()
            },
        )),
        ..State::default()
    };
    // Rejected by the predicate, so it must not be remembered as "already reported": a later
    // advertisement from the same peer that does satisfy the filter has to get through.
    let mut weak = observation("AA:BB");
    weak.rssi = Some(-60);
    assert!(scan_event(&mut state, &weak).is_none());
    let mut strong = observation("AA:BB");
    strong.rssi = Some(-30);
    assert!(scan_event(&mut state, &strong).is_some());
}

#[test]
fn no_scan_means_no_observation() {
    let mut state = State::default();
    assert!(scan_event(&mut state, &observation("AA:BB")).is_none());
}

#[test]
fn the_observation_carries_what_the_seam_forwarded() {
    let mut state = scanning(false);
    let services = vec!["0000fd60-0000-4000-8000-000000000000".to_owned()];
    let manufacturer = [blehub::ManufacturerData {
        company_id: 0x004c,
        payload: vec![0x10, 0x20],
    }];
    let service_data = [ServiceData {
        service_uuid: uuid("fe00"),
        payload: vec![0xb1, 0xeb],
    }];
    let observation = ScanObservation {
        identity: "AA:BB",
        local_name: Some("BleHubMultiRfV2DKA"),
        service_uuids: &services,
        manufacturer_data: &manufacturer,
        service_data: &service_data,
        rssi: Some(-42),
        connectable: Some(true),
    };
    let Some(BleEvent::AdvertisementObserved { advertisement }) =
        scan_event(&mut state, &observation)
    else {
        panic!("the advertisement is reported");
    };
    assert_eq!(advertisement.rssi, Some(-42));
    assert_eq!(
        advertisement.local_name.as_deref(),
        Some("BleHubMultiRfV2DKA")
    );
    assert_eq!(
        advertisement.advertised_services[0].value,
        "0000fd60-0000-4000-8000-000000000000"
    );
    assert_eq!(advertisement.manufacturer_data.len(), 1);
    assert_eq!(advertisement.manufacturer_data[0].company_id, 0x004c);
    // Service data rides the same callback as the manufacturer sections: a peer that sent one
    // must appear with it, not with an empty list.
    assert_eq!(advertisement.service_data.len(), 1);
    assert_eq!(
        advertisement.service_data[0].service_uuid.value,
        "0000fe00-0000-1000-8000-00805f9b34fb"
    );
    assert_eq!(advertisement.service_data[0].payload, vec![0xb1, 0xeb]);
}
