use super::*;

#[test]
fn frames_are_tagged_by_type_and_scan_filters_default_cleanly() {
    let json = to_json(&ServerFrame::Bye);
    assert_eq!(json, r#"{"type":"bye"}"#);

    let request: ClientRequest = parse_request(r#"{"type":"scanStart"}"#).unwrap();
    assert_eq!(
        request,
        ClientRequest::ScanStart {
            millis: None,
            filters: ScanFilters::default(),
        }
    );

    let legacy: ClientRequest = parse_request(r#"{"type":"scanStart","millis":5000}"#).unwrap();
    assert_eq!(
        legacy,
        ClientRequest::ScanStart {
            millis: Some(5000),
            filters: ScanFilters::default(),
        }
    );
}

#[test]
fn gatt_invalidation_names_the_exact_connection_and_session() {
    let frame = ServerFrame::GattInvalidated {
        connection: "18446744073709551615".into(),
        session: "9007199254740993".into(),
    };
    let json = r#"{"type":"gattInvalidated","connection":"18446744073709551615","session":"9007199254740993"}"#;
    assert_eq!(to_json(&frame), json);
    assert_eq!(serde_json::from_str::<ServerFrame>(json).unwrap(), frame);
}

#[test]
fn connect_cancel_and_bond_round_trip() {
    let one_shot: ClientRequest = parse_request(r#"{"type":"connect","peripheral":"7"}"#).unwrap();
    assert_eq!(
        one_shot,
        ClientRequest::Connect {
            request_id: None,
            peripheral: "7".to_owned(),
            auto_connect: false,
            timeout_ms: None,
        }
    );

    let standing = ClientRequest::Connect {
        request_id: Some("attempt-1".into()),
        peripheral: "7".to_owned(),
        auto_connect: true,
        timeout_ms: Some(45_000),
    };
    assert_eq!(parse_request(&to_json(&standing)).unwrap(), standing);

    let bare: ClientRequest = parse_request(r#"{"type":"cancel"}"#).unwrap();
    assert_eq!(
        bare,
        ClientRequest::Cancel {
            request_id: None,
            operation: None
        }
    );
    assert!(!to_json(&bare).contains("requestId"));
    let named = ClientRequest::Cancel {
        request_id: Some("attempt-1".into()),
        operation: Some(OperationKind::Connect),
    };
    assert_eq!(parse_request(&to_json(&named)).unwrap(), named);

    let answer = ServerFrame::CancelResult {
        request_id: Some("attempt-1".into()),
        operation: Some(OperationKind::Connect),
        outcome: CancelOutcome::NotInFlight,
    };
    let json = to_json(&answer);
    assert_eq!(serde_json::from_str::<ServerFrame>(&json).unwrap(), answer);
    assert!(json.contains(r#""outcome":"notInFlight""#));

    for frame in [
        answer,
        ServerFrame::Connected {
            request_id: Some("attempt-1".into()),
            connection: "11".into(),
        },
        ServerFrame::request_error("invalid peripheral").with_connect_id(Some("attempt-1".into())),
    ] {
        let json = to_json(&frame);
        assert!(json.contains(r#""requestId":"attempt-1""#));
        assert_eq!(serde_json::from_str::<ServerFrame>(&json).unwrap(), frame);
    }

    let bond = ClientRequest::CreateBond {
        connection: "9".to_owned(),
        pin: Some("123456".to_owned()),
        timeout_ms: Some(60_000),
    };
    assert_eq!(parse_request(&to_json(&bond)).unwrap(), bond);
}

#[test]
fn wire_only_enums_spell_display_and_serde_identically() {
    fn pin<T: std::fmt::Display + serde::Serialize>(
        value: T,
        label: &'static str,
        seen: &mut Vec<&'static str>,
    ) {
        assert_eq!(value.to_string(), label);
        assert_eq!(to_json(&value), format!("\"{label}\""));
        assert!(!seen.contains(&label));
        seen.push(label);
    }

    let mut seen = Vec::new();
    for (category, label) in [
        (ErrorCategory::Protocol, "protocol"),
        (ErrorCategory::Identity, "identity"),
        (ErrorCategory::Request, "request"),
        (ErrorCategory::Host, "host"),
        (ErrorCategory::Adapter, "adapter"),
    ] {
        pin(category, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (source, label) in [
        (AdoptSource::Key, "key"),
        (AdoptSource::Platform, "platform"),
    ] {
        pin(source, label, &mut seen);
    }
}

#[test]
fn typed_frames_serialize_with_canonical_wire_shapes() {
    let frame = ServerFrame::Adapter {
        adapter: AdapterSnapshot {
            state: AdapterState::PoweredOff,
            scan_authorization: AuthorizationState::Denied,
            connection_authorization: AuthorizationState::NotRequired,
            name: None,
        },
    };
    assert_eq!(
        to_json(&frame),
        r#"{"type":"adapter","adapter":{"state":"poweredOff","scanAuthorization":"denied","connectionAuthorization":"notRequired","name":null}}"#
    );

    let mtu = ServerFrame::Mtu {
        connection: "1".to_owned(),
        info: MtuInfo {
            mtu: Some(247),
            maximum_write_with_response: Some(244),
            maximum_write_without_response: Some(244),
        },
    };
    assert_eq!(
        to_json(&mtu),
        r#"{"type":"mtu","connection":"1","mtu":247,"maximumWriteWithResponse":244,"maximumWriteWithoutResponse":244}"#
    );

    let phy = ServerFrame::Phy {
        connection: "1".to_owned(),
        info: PhyInfo {
            tx_phy: BlePhy::Le2m,
            rx_phy: BlePhy::Le2m,
        },
    };
    assert_eq!(
        to_json(&phy),
        r#"{"type":"phy","connection":"1","txPhy":"le2m","rxPhy":"le2m"}"#
    );
    let phy_req = ClientRequest::RequestPhy {
        connection: "1".to_owned(),
        preference: PhyPreference::le_2m(),
    };
    assert_eq!(parse_request(&to_json(&phy_req)).unwrap(), phy_req);

    let error = ServerFrame::Error {
        request_id: None,
        cancel_request_id: None,
        category: ErrorCategory::Adapter,
        failure: OperationFailure::new(
            FailureDomain::Submission,
            "scan_active",
            "a scan lane is already open",
        ),
    };
    assert_eq!(
        to_json(&error),
        r#"{"type":"error","category":"adapter","domain":"submission","code":"scan_active","message":"a scan lane is already open"}"#
    );

    let event = ServerFrame::Event {
        peripheral: "1".to_owned(),
        rssi: Some(-52),
        name: Some("Sensor".to_owned()),
        services: vec!["0000180d-0000-1000-8000-00805f9b34fb".to_owned()],
        manufacturer_data: vec![WireManufacturerData {
            company_id: 0x0059,
            payload: base64_encode(&[0x01, 0x02]),
        }],
        service_data: vec![WireServiceData {
            service_uuid: BluetoothUuid {
                value: "0000180d-0000-1000-8000-00805f9b34fb".to_owned(),
            },
            payload: base64_encode(&[0xaa]),
        }],
        connectable: Some(true),
    };
    assert_eq!(
        serde_json::from_str::<ServerFrame>(&to_json(&event)).unwrap(),
        event
    );
}
