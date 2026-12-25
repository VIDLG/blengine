use super::*;
use crate::{
    AdapterState, AndroidScanMode, AndroidScanPhy, AuthorizationState, BlePhy, BondState,
    CodedPhyOption, ConnectionEndReason, ConnectionPriority, DeviceQueryKind,
    NotificationEndReason, NotificationMode, NotificationModeRequest, OperationKind, Platform,
    PlatformErrorDetails, WriteType,
};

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
    assert_eq!(base64_decode("aGVsbG8"), None);
    assert_eq!(base64_decode("not base64!"), None);
    assert_eq!(base64_decode("a=b="), None, "padding must be trailing");
}

#[test]
fn scan_filters_convert_to_validated_platform_predicates() {
    assert_eq!(
        ScanFilters::default().scan_options(),
        Ok(ScanOptions::default())
    );

    let filters = ScanFilters {
        service_uuids: vec![
            "1815".to_owned(),
            "fd600000-0000-4000-8000-000000000000".to_owned(),
        ],
        name_prefix: Some("Sensor".to_owned()),
        exact_name: None,
        min_rssi: Some(-70),
        company_id: Some(0x0059),
        manufacturer_data: Some(ManufacturerDataPredicate {
            company_id: 0x0059,
            data: base64_encode(&[0x01, 0x02]),
            mask: Some(base64_encode(&[0xff, 0x0f])),
        }),
        android: Some(AndroidScanOptions {
            scan_mode: Some(AndroidScanMode::LowLatency),
            phy: Some(AndroidScanPhy::Le1m),
            report_delay_ms: Some(0),
            legacy: Some(true),
        }),
        allow_duplicates: true,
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
    assert_eq!(options.name_prefix.as_deref(), Some("Sensor"));
    assert_eq!(options.min_rssi, Some(-70));
    assert_eq!(options.company_id, Some(0x0059));
    assert!(options.allow_duplicates);
    assert_eq!(
        options.android,
        Some(AndroidScanOptions {
            scan_mode: Some(AndroidScanMode::LowLatency),
            phy: Some(AndroidScanPhy::Le1m),
            report_delay_ms: Some(0),
            legacy: Some(true),
        })
    );
    let manufacturer = options.manufacturer_data.expect("the predicate survived");
    assert_eq!(manufacturer.data, vec![0x01, 0x02]);
    assert_eq!(manufacturer.mask, Some(vec![0xff, 0x0f]));
}

#[test]
fn unusable_scan_filters_are_rejected() {
    let invalid_uuid = ScanFilters {
        service_uuids: vec!["not-a-uuid".to_owned()],
        ..ScanFilters::default()
    };
    assert!(invalid_uuid.scan_options().is_err());

    let invalid_base64 = ScanFilters {
        manufacturer_data: Some(ManufacturerDataPredicate {
            company_id: 1,
            data: "not base64!".to_owned(),
            mask: None,
        }),
        ..ScanFilters::default()
    };
    assert!(invalid_base64.scan_options().is_err());

    let mismatched_mask = ScanFilters {
        manufacturer_data: Some(ManufacturerDataPredicate {
            company_id: 1,
            data: base64_encode(&[0x01, 0x02]),
            mask: Some(base64_encode(&[0xff])),
        }),
        ..ScanFilters::default()
    };
    assert!(matches!(
        mismatched_mask.scan_options(),
        Err(ScanFilterError::InvalidFilter(_))
    ));

    let over_limit_filters = ScanFilters {
        service_uuids: vec!["not-a-uuid".to_owned(); crate::MAX_SERVICE_UUIDS + 1],
        ..ScanFilters::default()
    };
    assert!(matches!(
        over_limit_filters.scan_options(),
        Err(ScanFilterError::InvalidFilter(msg)) if msg.contains(&crate::MAX_SERVICE_UUIDS.to_string())
    ));
}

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
    let too_many: Vec<String> = (0..=crate::MAX_SERVICE_UUIDS)
        .map(|_| "180d".to_owned())
        .collect();
    assert!(
        canonical_uuids(&too_many)
            .expect_err("over-limit UUID list must fail")
            .contains(&crate::MAX_SERVICE_UUIDS.to_string())
    );

    assert_eq!(parse_id("connection", "42"), Ok(42));
    assert_eq!(
        parse_id("connection", "4x").expect_err("not an id"),
        "`connection` `4x` is not a decimal id"
    );
}

#[test]
fn platform_details_and_uuids_serialize_losslessly() {
    let details = PlatformErrorDetails {
        platform: Platform::Android,
        code: Some("133".to_owned()),
        name: Some("GATT_ERROR".to_owned()),
        message: Some("status 133".to_owned()),
        status: Some(133),
        att_code: Some(0x0d),
    };
    assert_eq!(
        serde_json::to_string(&details).unwrap(),
        r#"{"platform":"android","code":"133","name":"GATT_ERROR","message":"status 133","status":133,"attCode":13}"#
    );

    let decoded: BluetoothUuid = serde_json::from_str("\"180D\"").unwrap();
    assert_eq!(decoded.value, "0000180d-0000-1000-8000-00805f9b34fb");
    let upper: BluetoothUuid =
        serde_json::from_str("\"0000180D-0000-1000-8000-00805F9B34FB\"").unwrap();
    assert_eq!(decoded, upper);
    assert!(serde_json::from_str::<BluetoothUuid>("\"not-a-uuid\"").is_err());
}

#[test]
fn every_core_wire_enum_matches_display_and_serde() {
    fn pin<T: std::fmt::Display + serde::Serialize>(
        value: T,
        label: &'static str,
        seen: &mut Vec<&'static str>,
    ) {
        assert_eq!(value.to_string(), label);
        assert_eq!(
            serde_json::to_string(&value).unwrap(),
            format!("\"{label}\"")
        );
        assert!(!seen.contains(&label), "duplicate `{label}`");
        seen.push(label);
    }

    let mut seen = Vec::new();
    for (state, label) in [
        (AdapterState::Unknown, "unknown"),
        (AdapterState::Resetting, "resetting"),
        (AdapterState::Unavailable, "unavailable"),
        (AdapterState::PoweredOff, "poweredOff"),
        (AdapterState::PoweredOn, "poweredOn"),
    ] {
        pin(state, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (state, label) in [
        (AuthorizationState::NotRequired, "notRequired"),
        (AuthorizationState::NotDetermined, "notDetermined"),
        (AuthorizationState::Denied, "denied"),
        (AuthorizationState::Restricted, "restricted"),
        (AuthorizationState::Authorized, "authorized"),
    ] {
        pin(state, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (state, label) in [
        (BondState::None, "none"),
        (BondState::Bonding, "bonding"),
        (BondState::Bonded, "bonded"),
    ] {
        pin(state, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (kind, label) in [
        (DeviceQueryKind::Connected, "connected"),
        (DeviceQueryKind::Bonded, "bonded"),
        (DeviceQueryKind::Companion, "companion"),
    ] {
        pin(kind, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (mode, label) in [
        (NotificationMode::Notification, "notification"),
        (NotificationMode::Indication, "indication"),
    ] {
        pin(mode, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (mode, label) in [
        (NotificationModeRequest::PlatformDefault, "platformDefault"),
        (NotificationModeRequest::RequireNotification, "notification"),
        (NotificationModeRequest::RequireIndication, "indication"),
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
        pin(platform, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (priority, label) in [
        (ConnectionPriority::Balanced, "balanced"),
        (ConnectionPriority::High, "high"),
        (ConnectionPriority::LowPower, "lowPower"),
    ] {
        pin(priority, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (phy, label) in [
        (BlePhy::Le1m, "le1m"),
        (BlePhy::Le2m, "le2m"),
        (BlePhy::LeCoded, "leCoded"),
    ] {
        pin(phy, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (opt, label) in [
        (CodedPhyOption::NoPreferred, "noPreferred"),
        (CodedPhyOption::S2, "s2"),
        (CodedPhyOption::S8, "s8"),
    ] {
        pin(opt, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (kind, label) in [
        (OperationKind::ScanStart, "scanStart"),
        (OperationKind::ScanStop, "scanStop"),
        (OperationKind::Connect, "connect"),
        (OperationKind::Disconnect, "disconnect"),
        (OperationKind::DiscoverGatt, "discoverGatt"),
        (OperationKind::ReadCharacteristic, "readCharacteristic"),
        (OperationKind::WriteCharacteristic, "writeCharacteristic"),
        (OperationKind::ReadDescriptor, "readDescriptor"),
        (OperationKind::WriteDescriptor, "writeDescriptor"),
        (OperationKind::ReadRssi, "readRssi"),
        (OperationKind::Mtu, "mtu"),
        (OperationKind::Phy, "phy"),
        (
            OperationKind::SetConnectionPriority,
            "setConnectionPriority",
        ),
        (OperationKind::RefreshGattCache, "refreshGattCache"),
        (OperationKind::Bond, "bond"),
        (OperationKind::QueryDevices, "queryDevices"),
        (OperationKind::AdoptPlatform, "adoptPlatform"),
        (OperationKind::Subscribe, "subscribe"),
        (OperationKind::Unsubscribe, "unsubscribe"),
    ] {
        pin(kind, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (by, label) in [
        (ConnectionEndReason::Requested, "requested"),
        (ConnectionEndReason::Unrequested, "unrequested"),
        (ConnectionEndReason::OwnerClosed, "ownerClosed"),
    ] {
        pin(by, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (reason, label) in [
        (NotificationEndReason::Disabled, "disabled"),
        (NotificationEndReason::ConnectionClosed, "connectionClosed"),
        (NotificationEndReason::GattInvalidated, "gattInvalidated"),
        (NotificationEndReason::OwnerClosed, "ownerClosed"),
    ] {
        pin(reason, label, &mut seen);
    }

    let mut seen = Vec::new();
    for (write_type, label) in [
        (WriteType::WithResponse, "withResponse"),
        (WriteType::WithoutResponse, "withoutResponse"),
    ] {
        pin(write_type, label, &mut seen);
    }
}
