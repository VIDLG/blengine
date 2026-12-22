//! Every predicate, and the two facts that are easy to get wrong: absent RSSI and masked payloads.

use bleng_core::ManufacturerDataFilter;

use super::*;

fn options() -> ScanOptions {
    ScanOptions::default()
}

fn facts<'a>(name: Option<&'a str>, rssi: Option<i16>) -> Facts<'a> {
    Facts {
        local_name: name,
        rssi,
        manufacturer_data: &[],
    }
}

#[test]
fn an_empty_filter_accepts_everything() {
    assert!(matches(&options(), facts(None, None)));
    assert!(matches(&options(), facts(Some("Any"), Some(-90))));
}

#[test]
fn a_name_prefix_requires_a_name() {
    let mut filter = options();
    filter.name_prefix = Some("Sensor".to_owned());
    assert!(matches(&filter, facts(Some("Sensor-A"), None)));
    // An advertisement with no name at all is not a prefix match.
    assert!(!matches(&filter, facts(None, None)));
    assert!(!matches(&filter, facts(Some("OtherPeer"), None)));
}

#[test]
fn an_exact_name_is_equality_not_a_prefix() {
    let mut filter = options();
    filter.exact_name = Some("Sensor".to_owned());
    assert!(matches(&filter, facts(Some("Sensor"), None)));
    assert!(!matches(&filter, facts(Some("Sensor2"), None)));
    assert!(!matches(&filter, facts(None, None)));
}

#[test]
fn an_absent_rssi_never_satisfies_a_minimum() {
    let mut filter = options();
    filter.min_rssi = Some(-70);
    assert!(matches(&filter, facts(None, Some(-60))));
    assert!(matches(&filter, facts(None, Some(-70))));
    assert!(!matches(&filter, facts(None, Some(-71))));
    // Guessing a strength the peer did not report would be a claim it never made.
    assert!(!matches(&filter, facts(None, None)));
}

#[test]
fn a_company_id_matches_any_entry_with_that_company() {
    let mut filter = options();
    filter.company_id = Some(0x004c);
    let entries = [
        ManufacturerData {
            company_id: 0x0059,
            payload: vec![1],
        },
        ManufacturerData {
            company_id: 0x004c,
            payload: vec![2],
        },
    ];
    let observed = Facts {
        local_name: None,
        rssi: None,
        manufacturer_data: &entries,
    };
    assert!(matches(&filter, observed));
    filter.company_id = Some(0x1234);
    assert!(!matches(&filter, observed));
}

#[test]
fn a_manufacturer_payload_matches_by_prefix_or_mask() {
    fn check(filter: &ScanOptions, company_id: u16, payload: Vec<u8>) -> bool {
        let entries = [ManufacturerData {
            company_id,
            payload,
        }];
        matches(
            filter,
            Facts {
                local_name: None,
                rssi: None,
                manufacturer_data: &entries,
            },
        )
    }

    let mut filter = options();
    filter.manufacturer_data = Some(ManufacturerDataFilter {
        company_id: 0x0059,
        data: vec![0x0a, 0x0b],
        mask: None,
    });
    assert!(check(&filter, 0x0059, vec![0x0a, 0x0b, 0xff]));
    // A shorter payload cannot contain the prefix.
    assert!(!check(&filter, 0x0059, vec![0x0a]));
    // A different company is not the same entry, whatever the payload says.
    assert!(!check(&filter, 0x004c, vec![0x0a, 0x0b]));

    // Masked equality: only the masked bits are compared.
    filter.manufacturer_data = Some(ManufacturerDataFilter {
        company_id: 0x0059,
        data: vec![0x0a],
        mask: Some(vec![0xf0]),
    });
    assert!(check(&filter, 0x0059, vec![0x0f]));
    assert!(!check(&filter, 0x0059, vec![0x1f]));
    // A mask of the wrong length is not a partial comparison.
    filter.manufacturer_data = Some(ManufacturerDataFilter {
        company_id: 0x0059,
        data: vec![0x0a],
        mask: Some(vec![0xf0, 0x0f]),
    });
    assert!(!check(&filter, 0x0059, vec![0x0a]));
}

#[test]
fn an_unparsed_manufacturer_section_matches_no_manufacturer_filter() {
    let mut filter = options();
    filter.company_id = Some(0x0059);
    // Android's seam does not parse the sections; the refusal happens at dispatch, and this is what
    // the predicate would answer if it ever saw one.
    assert!(!matches(&filter, facts(Some("Sensor"), Some(-40))));
}

#[test]
fn matches_advertisement_uses_any_service_and_and_between_filter_groups() {
    let uuid = |value: &str| bleng_core::BluetoothUuid {
        value: value.to_owned(),
    };
    let observation = bleng_core::AdvertisementObservation {
        scan_session_id: bleng_core::ScanSessionId { value: 1 },
        peripheral_id: bleng_core::PeripheralId { value: 2 },
        local_name: Some("Sensor Fixture".to_owned()),
        advertised_services: vec![uuid("0000180d-0000-1000-8000-00805f9b34fb")],
        manufacturer_data: vec![ManufacturerData {
            company_id: 0x1234,
            payload: vec![1, 2],
        }],
        service_data: Vec::new(),
        rssi: Some(-42),
        connectable: None,
    };

    let matching = ScanOptions {
        service_uuids: vec![
            uuid("0000180f-0000-1000-8000-00805f9b34fb"),
            uuid("0000180d-0000-1000-8000-00805f9b34fb"),
        ],
        name_prefix: Some("Sensor".to_owned()),
        company_id: Some(0x1234),
        ..ScanOptions::default()
    };
    assert!(matches_advertisement(&matching, &observation));

    let wrong_service = ScanOptions {
        service_uuids: vec![uuid("0000180f-0000-1000-8000-00805f9b34fb")],
        ..matching
    };
    assert!(!matches_advertisement(&wrong_service, &observation));
}

#[test]
fn scan_tracker_handles_deduplication_enrichment_and_idempotent_stop() {
    let mut tracker = ScanTracker::new();
    let session = bleng_core::ScanSessionId { value: 42 };
    assert_eq!(tracker.stop_check(session), StopScanCheck::NotActive);

    tracker.start(session, ScanOptions::default());
    assert!(tracker.is_active());
    assert_eq!(tracker.stop_check(session), StopScanCheck::Active);

    let adv_ind = AdvertisementObservation {
        scan_session_id: session,
        peripheral_id: bleng_core::PeripheralId { value: 1 },
        local_name: None,
        advertised_services: vec![bleng_core::BluetoothUuid {
            value: "fd700000-0000-4000-8000-000000000000".to_owned(),
        }],
        manufacturer_data: Vec::new(),
        service_data: Vec::new(),
        rssi: Some(-53),
        connectable: Some(true),
    };
    let adv_ind_rssi_jitter = AdvertisementObservation {
        rssi: Some(-58),
        ..adv_ind.clone()
    };
    let scan_rsp = AdvertisementObservation {
        local_name: Some("Sensor-B".to_owned()),
        service_data: vec![bleng_core::ServiceData {
            service_uuid: bleng_core::BluetoothUuid {
                value: "0000fe00-0000-1000-8000-00805f9b34fb".to_owned(),
            },
            payload: vec![0xb1, 0xeb],
        }],
        ..adv_ind.clone()
    };

    let active = tracker.active_mut().unwrap();
    // Initial ADV_IND is delivered; RSSI-only repeat is coalesced.
    assert!(active.should_deliver_advertisement("AA:BB", &adv_ind));
    assert!(!active.should_deliver_advertisement("AA:BB", &adv_ind_rssi_jitter));
    // Merged SCAN_RSP introduces local_name and service_data -> delivered.
    assert!(active.should_deliver_advertisement("AA:BB", &scan_rsp));
    // Subsequent identical SCAN_RSP or subset ADV_IND repeats do not oscillate or duplicate.
    assert!(!active.should_deliver_advertisement("AA:BB", &scan_rsp));
    assert!(!active.should_deliver_advertisement("AA:BB", &adv_ind));

    tracker.finish_stop(session);
    assert!(!tracker.is_active());
    assert_eq!(tracker.stop_check(session), StopScanCheck::AlreadyStopped);
    assert_eq!(
        tracker.stop_check(bleng_core::ScanSessionId { value: 43 }),
        StopScanCheck::NotActive
    );

    tracker.reset();
    assert_eq!(tracker.stop_check(session), StopScanCheck::NotActive);
}

#[test]
fn has_software_predicates_matches_every_software_filter_field() {
    assert!(!has_software_predicates(&ScanOptions::default()));
    assert!(!has_software_predicates(&ScanOptions {
        service_uuids: vec![bleng_core::BluetoothUuid {
            value: "0000180d-0000-1000-8000-00805f9b34fb".to_owned(),
        }],
        allow_duplicates: false,
        ..ScanOptions::default()
    }));
    assert!(has_software_predicates(&ScanOptions {
        name_prefix: Some("Ble".to_owned()),
        ..ScanOptions::default()
    }));
    assert!(has_software_predicates(&ScanOptions {
        exact_name: Some("Sensor".to_owned()),
        ..ScanOptions::default()
    }));
    assert!(has_software_predicates(&ScanOptions {
        company_id: Some(0x0059),
        ..ScanOptions::default()
    }));
    assert!(has_software_predicates(&ScanOptions {
        manufacturer_data: Some(ManufacturerDataFilter {
            company_id: 0x0059,
            data: vec![1],
            mask: None,
        }),
        ..ScanOptions::default()
    }));
    assert!(has_software_predicates(&ScanOptions {
        min_rssi: Some(-70),
        ..ScanOptions::default()
    }));
}

#[test]
fn duplicate_company_id_and_service_uuid_entries_do_not_oscillate_when_deduplicating() {
    let mut tracker = ScanTracker::new();
    let session = bleng_core::ScanSessionId { value: 9 };
    tracker.start(session, ScanOptions::default());
    let active = tracker.active_mut().unwrap();

    let service_uuid = bleng_core::BluetoothUuid {
        value: "0000feaa-0000-1000-8000-00805f9b34fb".to_owned(),
    };
    let multi_record = AdvertisementObservation {
        scan_session_id: session,
        peripheral_id: bleng_core::PeripheralId { value: 1 },
        local_name: None,
        advertised_services: Vec::new(),
        manufacturer_data: vec![
            ManufacturerData {
                company_id: 0x004c,
                payload: vec![0x01, 0x02],
            },
            ManufacturerData {
                company_id: 0x004c,
                payload: vec![0x03, 0x04],
            },
        ],
        service_data: vec![
            ServiceData {
                service_uuid: service_uuid.clone(),
                payload: vec![0x10],
            },
            ServiceData {
                service_uuid: service_uuid.clone(),
                payload: vec![0x20],
            },
        ],
        rssi: Some(-50),
        connectable: Some(true),
    };

    assert!(active.should_deliver_advertisement("PEER-1", &multi_record));
    assert!(!active.should_deliver_advertisement("PEER-1", &multi_record));
    assert!(!active.should_deliver_advertisement("PEER-1", &multi_record));

    let with_new_payload = AdvertisementObservation {
        manufacturer_data: vec![ManufacturerData {
            company_id: 0x004c,
            payload: vec![0x05, 0x06],
        }],
        ..multi_record.clone()
    };
    assert!(active.should_deliver_advertisement("PEER-1", &with_new_payload));
    assert!(!active.should_deliver_advertisement("PEER-1", &with_new_payload));
    assert!(!active.should_deliver_advertisement("PEER-1", &multi_record));
}

#[test]
fn shortened_and_complete_local_name_alternation_coalesces_without_oscillation() {
    let mut tracker = ScanTracker::new();
    let session = bleng_core::ScanSessionId { value: 10 };
    tracker.start(session, ScanOptions::default());
    let active = tracker.active_mut().unwrap();

    let adv_with_name = |name: &str| AdvertisementObservation {
        scan_session_id: session,
        peripheral_id: bleng_core::PeripheralId { value: 2 },
        local_name: Some(name.to_owned()),
        advertised_services: Vec::new(),
        manufacturer_data: Vec::new(),
        service_data: Vec::new(),
        rssi: Some(-55),
        connectable: Some(true),
    };

    // Shortened ADV_IND then complete SCAN_RSP: enrich once, then coalesce both directions.
    let shortened = adv_with_name("Sensor");
    let complete = adv_with_name("Sensor-A");
    assert!(active.should_deliver_advertisement("PEER-A", &shortened));
    assert!(active.should_deliver_advertisement("PEER-A", &complete));
    assert!(!active.should_deliver_advertisement("PEER-A", &shortened));
    assert!(!active.should_deliver_advertisement("PEER-A", &complete));
    assert!(!active.should_deliver_advertisement("PEER-A", &shortened));

    // Complete first, then shortened prefix: must not downgrade or re-deliver.
    assert!(active.should_deliver_advertisement("PEER-B", &complete));
    assert!(!active.should_deliver_advertisement("PEER-B", &shortened));

    // Non-prefix A <-> B alternation also settles without infinite oscillation.
    let name_a = adv_with_name("Alpha");
    let name_b = adv_with_name("Beta");
    assert!(active.should_deliver_advertisement("PEER-C", &name_a));
    assert!(active.should_deliver_advertisement("PEER-C", &name_b));
    assert!(!active.should_deliver_advertisement("PEER-C", &name_a));
    assert!(!active.should_deliver_advertisement("PEER-C", &name_b));
}

#[test]
fn advertised_services_history_is_bounded_per_peer() {
    let mut tracker = ScanTracker::new();
    let session = bleng_core::ScanSessionId { value: 11 };
    tracker.start(session, ScanOptions::default());
    let active = tracker.active_mut().unwrap();

    for idx in 0u32..64 {
        let uuid = bleng_core::BluetoothUuid {
            value: format!("0000{idx:04x}-0000-1000-8000-00805f9b34fb"),
        };
        let obs = AdvertisementObservation {
            scan_session_id: session,
            peripheral_id: bleng_core::PeripheralId { value: 3 },
            local_name: None,
            advertised_services: vec![uuid],
            manufacturer_data: Vec::new(),
            service_data: Vec::new(),
            rssi: Some(-60),
            connectable: Some(true),
        };
        assert!(active.should_deliver_advertisement("PEER-CAP", &obs));
    }
    let seen = active.seen.get("PEER-CAP").expect("peer entry");
    assert_eq!(
        seen.advertised_services.len(),
        MAX_SEEN_DATA_ENTRIES_PER_PEER
    );
}
