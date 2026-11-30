use super::*;

#[test]
fn base64_round_trips() {
    for case in [
        &b""[..],
        &b"a"[..],
        &b"ab"[..],
        &b"abc"[..],
        &b"hello"[..],
        &[0u8, 255, 1, 2, 3][..],
    ] {
        let encoded = base64_encode(case);
        assert_eq!(base64_decode(&encoded).as_deref(), Some(case));
    }
    assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
    assert_eq!(base64_encode(b"f"), "Zg==");
    // Canonical padding is required on input: the wire format is `STANDARD`
    // base64, and a malformed value is a client bug, not a write.
    assert_eq!(base64_decode("aGVsbG8"), None);
    assert_eq!(base64_decode("not base64!"), None);
    assert_eq!(base64_decode("a=b="), None, "padding must be trailing");
}

#[test]
fn frames_are_tagged_by_type() {
    let json = to_json(&ServerFrame::Bye);
    assert_eq!(json, r#"{"type":"bye"}"#);

    let request: ClientRequest = parse_request(r#"{"type":"scan_start"}"#).unwrap();
    assert_eq!(
        request,
        ClientRequest::ScanStart {
            millis: None,
            filters: ScanFilters::default(),
        }
    );
}

#[test]
fn scan_filters_default_to_the_unfiltered_scan() {
    // An older client that knows only `millis` must keep decoding, and the empty
    // filter set must be the same request it used to send.
    let legacy: ClientRequest = parse_request(r#"{"type":"scan_start","millis":5000}"#).unwrap();
    assert_eq!(
        legacy,
        ClientRequest::ScanStart {
            millis: Some(5000),
            filters: ScanFilters::default(),
        }
    );

    let empty: ClientRequest = parse_request(r#"{"type":"scan_start","filters":{}}"#).unwrap();
    assert_eq!(
        empty,
        ClientRequest::ScanStart {
            millis: None,
            filters: ScanFilters::default(),
        }
    );
    assert_eq!(
        ScanFilters::default().scan_options(),
        Ok(ScanOptions::default())
    );
}

#[test]
fn scan_filters_round_trip_and_become_a_platform_predicate() {
    let request = ClientRequest::ScanStart {
        millis: Some(3000),
        filters: ScanFilters {
            service_uuids: vec![
                "1815".to_owned(),
                "fd600000-0000-4000-8000-000000000000".to_owned(),
            ],
            name_prefix: Some("BleHub".to_owned()),
            exact_name: None,
            min_rssi: Some(-70),
            company_id: Some(0x0059),
            manufacturer_data: Some(ManufacturerDataFilterDto {
                company_id: 0x0059,
                data: base64_encode(&[0x01, 0x02]),
                mask: Some(base64_encode(&[0xff, 0x0f])),
            }),
            allow_duplicates: true,
        },
    };
    assert_eq!(parse_request(&to_json(&request)).unwrap(), request);

    let ClientRequest::ScanStart { filters, .. } = &request else {
        panic!("expected a scan request");
    };
    let options = filters.scan_options().expect("the filters are valid");
    assert_eq!(options.service_uuids.len(), 2);
    assert_eq!(
        options.service_uuids[0].value,
        "00001815-0000-1000-8000-00805f9b34fb"
    );
    assert_eq!(
        options.service_uuids[1].value,
        "fd600000-0000-4000-8000-000000000000"
    );
    assert_eq!(options.name_prefix.as_deref(), Some("BleHub"));
    assert_eq!(options.min_rssi, Some(-70));
    assert_eq!(options.company_id, Some(0x0059));
    assert!(options.allow_duplicates);
    let manufacturer = options.manufacturer_data.expect("the predicate survived");
    assert_eq!(manufacturer.data, vec![0x01, 0x02]);
    assert_eq!(manufacturer.mask, Some(vec![0xff, 0x0f]));
}

#[test]
fn an_unusable_scan_filter_is_an_error_not_an_unfiltered_scan() {
    let invalid_uuid = ScanFilters {
        service_uuids: vec!["not-a-uuid".to_owned()],
        ..ScanFilters::default()
    };
    assert!(invalid_uuid.scan_options().is_err());

    let invalid_base64 = ScanFilters {
        manufacturer_data: Some(ManufacturerDataFilterDto {
            company_id: 1,
            data: "not base64!".to_owned(),
            mask: None,
        }),
        ..ScanFilters::default()
    };
    assert!(invalid_base64.scan_options().is_err());

    // A mask that disagrees with the data length is refused by the scan contract
    // itself, so the daemon's dispatch (not this mapping) is where it fails.
    let mismatched_mask = ScanFilters {
        manufacturer_data: Some(ManufacturerDataFilterDto {
            company_id: 1,
            data: base64_encode(&[0x01, 0x02]),
            mask: Some(base64_encode(&[0xff])),
        }),
        ..ScanFilters::default()
    };
    assert!(mismatched_mask.scan_options().is_ok());
}

#[test]
fn connect_carries_the_auto_connect_flag() {
    // One-shot is the default: a client that omits the field decodes as `false`.
    let one_shot: ClientRequest = parse_request(r#"{"type":"connect","peripheral":"7"}"#).unwrap();
    assert_eq!(
        one_shot,
        ClientRequest::Connect {
            peripheral: "7".to_owned(),
            auto_connect: false,
        }
    );

    // The flag survives a full encode/decode round trip.
    let standing = ClientRequest::Connect {
        peripheral: "7".to_owned(),
        auto_connect: true,
    };
    assert_eq!(parse_request(&to_json(&standing)).unwrap(), standing);
}

#[test]
fn a_cancel_names_the_operation_and_is_optional() {
    // An old client never sends this frame; a new one may name the kind or not.
    let bare: ClientRequest = parse_request(r#"{"type":"cancel"}"#).unwrap();
    assert_eq!(bare, ClientRequest::Cancel { operation: None });
    let named = ClientRequest::Cancel {
        operation: Some(OperationKindDto::Connect),
    };
    assert_eq!(parse_request(&to_json(&named)).unwrap(), named);

    let answer = ServerFrame::CancelResult {
        operation: Some(OperationKindDto::Connect),
        cancelled: true,
    };
    let json = to_json(&answer);
    assert_eq!(serde_json::from_str::<ServerFrame>(&json).unwrap(), answer);
}

#[test]
fn a_companion_association_is_one_request_and_one_receipt() {
    let request = ClientRequest::AssociateCompanion {
        service_uuids: vec!["fd600000-0000-4000-8000-000000000000".to_owned()],
        display_name: Some("band".to_owned()),
    };
    assert_eq!(parse_request(&to_json(&request)).unwrap(), request);

    // Both fields are optional on the wire; the contract refuses an empty UUID list.
    let bare: ClientRequest = parse_request(r#"{"type":"associate_companion"}"#).unwrap();
    assert_eq!(
        bare,
        ClientRequest::AssociateCompanion {
            service_uuids: Vec::new(),
            display_name: None,
        }
    );

    let receipt = ServerFrame::CompanionAssociated;
    assert_eq!(
        serde_json::from_str::<ServerFrame>(&to_json(&receipt)).unwrap(),
        receipt
    );
}

/// The DTO enums *are* the wire vocabulary.
///
/// Each family is listed exhaustively from its **contract** enum, so a new contract variant fails
/// to compile here until somebody decides its wire value. Two things are pinned per value: `Display`
/// (what a log line or a CLI prints) and serde (what a fixture carries) must spell it identically —
/// they are two implementations of one decision — and no two variants of a family may collide.
#[test]
fn every_wire_value_spells_itself_the_same_way_twice() {
    fn pin<T: std::fmt::Display + serde::Serialize>(
        value: T,
        label: &'static str,
        seen: &mut Vec<&'static str>,
    ) {
        assert_eq!(
            value.to_string(),
            label,
            "Display and the pinned label disagree"
        );
        assert_eq!(
            to_json(&value),
            format!("\"{label}\""),
            "serde and the pinned label disagree"
        );
        assert!(
            !seen.contains(&label),
            "`{label}` is spelled twice in one family"
        );
        seen.push(label);
    }

    let mut seen = Vec::new();
    for (state, label) in [
        (AdapterState::Unknown, "unknown"),
        (AdapterState::Unavailable, "unavailable"),
        (AdapterState::PoweredOff, "powered_off"),
        (AdapterState::PoweredOn, "powered_on"),
    ] {
        pin(AdapterStateDto::from(state), label, &mut seen);
    }

    let mut seen = Vec::new();
    for (state, label) in [
        (AuthorizationState::NotRequired, "not_required"),
        (AuthorizationState::NotDetermined, "not_determined"),
        (AuthorizationState::Denied, "denied"),
        (AuthorizationState::Restricted, "restricted"),
        (AuthorizationState::Authorized, "authorized"),
    ] {
        pin(AuthorizationStateDto::from(state), label, &mut seen);
    }

    let mut seen = Vec::new();
    for (state, label) in [
        (BondState::None, "none"),
        (BondState::Bonding, "bonding"),
        (BondState::Bonded, "bonded"),
    ] {
        pin(BondStateDto::from(state), label, &mut seen);
    }

    let mut seen = Vec::new();
    for (kind, label) in [
        (DeviceQueryKind::Connected, "connected"),
        (DeviceQueryKind::Bonded, "bonded"),
        (DeviceQueryKind::Companion, "companion"),
    ] {
        pin(DeviceQueryKindDto::from(kind), label, &mut seen);
    }

    let mut seen = Vec::new();
    for (mode, label) in [
        (NotificationMode::Notification, "notification"),
        (NotificationMode::Indication, "indication"),
    ] {
        pin(NotificationModeStateDto::from(mode), label, &mut seen);
    }

    let mut seen = Vec::new();
    for (mode, label) in [
        (NotificationModeDto::PlatformDefault, "platform_default"),
        (NotificationModeDto::Notification, "notification"),
        (NotificationModeDto::Indication, "indication"),
    ] {
        pin(mode, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (platform, label) in [
        (Platform::Windows, "windows"),
        (Platform::Linux, "linux"),
        (Platform::Android, "android"),
        (Platform::Apple, "apple"),
        (Platform::Test, "test"),
    ] {
        pin(PlatformDto::from(platform), label, &mut seen);
    }

    let mut seen = Vec::new();
    for (priority, label) in [
        (ConnectionPriority::Balanced, "balanced"),
        (ConnectionPriority::High, "high"),
        (ConnectionPriority::LowPower, "low_power"),
    ] {
        pin(ConnectionPriorityDto::from(priority), label, &mut seen);
    }

    let mut seen = Vec::new();
    for (category, label) in [
        (ErrorCategoryDto::Protocol, "protocol"),
        (ErrorCategoryDto::Identity, "identity"),
        (ErrorCategoryDto::Request, "request"),
        (ErrorCategoryDto::Connect, "connect"),
        (ErrorCategoryDto::Notify, "notify"),
        (ErrorCategoryDto::Scan, "scan"),
        (ErrorCategoryDto::Host, "host"),
        (ErrorCategoryDto::Adapter, "adapter"),
    ] {
        pin(category, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (kind, label) in [
        (OperationKindDto::ScanStart, "scan_start"),
        (OperationKindDto::ScanStop, "scan_stop"),
        (OperationKindDto::Connect, "connect"),
        (OperationKindDto::Disconnect, "disconnect"),
        (OperationKindDto::DiscoverGatt, "discover_gatt"),
        (OperationKindDto::ReadCharacteristic, "read_characteristic"),
        (
            OperationKindDto::WriteCharacteristic,
            "write_characteristic",
        ),
        (OperationKindDto::ReadDescriptor, "read_descriptor"),
        (OperationKindDto::WriteDescriptor, "write_descriptor"),
        (OperationKindDto::ReadRssi, "read_rssi"),
        (OperationKindDto::Mtu, "mtu"),
        (
            OperationKindDto::SetConnectionPriority,
            "set_connection_priority",
        ),
        (OperationKindDto::RefreshGattCache, "refresh_gatt_cache"),
        (OperationKindDto::Bond, "bond"),
        (OperationKindDto::QueryDevices, "query_devices"),
        (OperationKindDto::AssociateCompanion, "associate_companion"),
        (OperationKindDto::SetAdapterEnabled, "set_adapter_enabled"),
        (OperationKindDto::Subscribe, "subscribe"),
        (OperationKindDto::Unsubscribe, "unsubscribe"),
    ] {
        pin(kind, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (by, label) in [
        (ConnectionEndByDto::Operator, "operator"),
        (ConnectionEndByDto::Unrequested, "unrequested"),
        (ConnectionEndByDto::Owner, "owner"),
    ] {
        pin(by, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (reason, label) in [
        (NotificationEndReasonDto::Disabled, "disabled"),
        (
            NotificationEndReasonDto::ConnectionClosed,
            "connection_closed",
        ),
        (NotificationEndReasonDto::OwnerClosed, "owner_closed"),
    ] {
        pin(reason, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (write_type, label) in [
        (WriteTypeDto::WithResponse, "with_response"),
        (WriteTypeDto::WithoutResponse, "without_response"),
    ] {
        pin(write_type, label, &mut seen);
    }
}

/// A typed frame field is the same string the label would have been: typing moved the vocabulary,
/// it did not change the wire. A fixture-level check lives in `tests/fixtures.rs`; this one fails
/// when a field is retyped without keeping its spelling.
#[test]
fn typed_frames_serialize_exactly_as_their_labels() {
    let frame = ServerFrame::Adapter {
        adapter: AdapterDto {
            state: AdapterState::PoweredOff.into(),
            scan_authorization: AuthorizationState::Denied.into(),
            connection_authorization: AuthorizationState::NotRequired.into(),
            name: None,
        },
    };
    // One shape for "what the radio is": a client reads `frame.adapter` here and in `hello`.
    assert_eq!(
        to_json(&frame),
        r#"{"type":"adapter","adapter":{"state":"powered_off","scan_authorization":"denied","connection_authorization":"not_required","name":null}}"#
    );

    // An error names its boundary (closed set) and, when that boundary has one, its own code
    // (open). The daemon answers with no code; an adapter projects its typed failure here.
    let error = ServerFrame::Error {
        category: ErrorCategoryDto::Adapter,
        code: Some("scan_active".to_owned()),
        message: "a scan lane is already open".to_owned(),
    };
    assert_eq!(
        to_json(&error),
        r#"{"type":"error","category":"adapter","code":"scan_active","message":"a scan lane is already open"}"#
    );

    let subscribed = ServerFrame::Subscribed {
        connection: "1".to_owned(),
        session: "2".to_owned(),
        characteristic: "3".to_owned(),
        subscription: "4".to_owned(),
        actual_mode: Some(NotificationMode::Indication.into()),
    };
    assert_eq!(
        to_json(&subscribed),
        r#"{"type":"subscribed","connection":"1","session":"2","characteristic":"3","subscription":"4","actual_mode":"indication"}"#
    );
}

/// Three carriers answer a UUID list and a decimal id; they must answer them the same way.
#[test]
fn uuid_lists_and_decimal_ids_have_one_rule() {
    let canonical =
        canonical_uuids(&["180D".to_owned(), "fff0".to_owned()]).expect("both are Bluetooth UUIDs");
    assert_eq!(canonical[0].value, "0000180d-0000-1000-8000-00805f9b34fb");
    assert_eq!(canonical[1].value, "0000fff0-0000-1000-8000-00805f9b34fb");
    assert_eq!(
        canonical_uuids(&["nope".to_owned()]).expect_err("not a UUID"),
        "`nope` is not a valid Bluetooth UUID"
    );

    assert_eq!(parse_id("connection", "42"), Ok(42));
    assert_eq!(
        parse_id("connection", "4x").expect_err("not an id"),
        "`connection` `4x` is not a decimal id"
    );
}

/// The wire mirror of the platform's own diagnostics keeps every field.
#[test]
fn platform_details_are_mirrored_losslessly() {
    let details = PlatformErrorDetails {
        platform: Platform::Android,
        code: Some("133".to_owned()),
        name: Some("GATT_ERROR".to_owned()),
        message: Some("status 133".to_owned()),
        status: Some(133),
        att_code: Some(0x0d),
    };
    assert_eq!(
        to_json(&PlatformDetailsDto::from(&details)),
        r#"{"platform":"android","code":"133","name":"GATT_ERROR","message":"status 133","status":133,"att_code":13}"#
    );
}
