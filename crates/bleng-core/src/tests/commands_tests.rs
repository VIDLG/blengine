use super::*;
use crate::*;

fn assert_invalid<T>(result: Result<T, CommandDispatchError>, detail: &str) {
    assert_eq!(
        result.err(),
        Some(CommandDispatchError::InvalidRequest {
            detail: detail.to_owned(),
        })
    );
}

#[test]
fn scan_options_enforce_wire_guards() {
    let valid = StartScanCommand {
        command_id: CommandId { value: 1 },
        scan_session_id: ScanSessionId { value: 2 },
        options: ScanOptions {
            android: None,
            service_uuids: vec![BluetoothUuid {
                value: "180D".to_owned(),
            }],
            name_prefix: Some("Sensor".to_owned()),
            company_id: Some(0x1234),
            exact_name: None,
            min_rssi: None,
            manufacturer_data: None,
            allow_duplicates: true,
        },
    };
    let canonical = valid.clone().validated().unwrap();
    assert_eq!(
        canonical.options.service_uuids,
        vec![BluetoothUuid {
            value: "0000180d-0000-1000-8000-00805f9b34fb".to_owned(),
        }]
    );

    let mut command = valid.clone();
    command.options.service_uuids = vec![BluetoothUuid {
        value: String::new(),
    }];
    assert_invalid(
        command.validated(),
        "service_uuids[0] is not a valid Bluetooth UUID",
    );

    let mut command = valid.clone();
    command.options.service_uuids = (0..257)
        .map(|_| BluetoothUuid {
            value: "180D".to_owned(),
        })
        .collect();
    assert_invalid(command.validated(), "service_uuids exceeds 256 entries");

    let mut command = valid.clone();
    command.options.name_prefix = Some(String::new());
    assert_invalid(command.validated(), "name_prefix must not be empty");

    let mut command = valid;
    command.options.name_prefix = Some("x".repeat(MAX_LOCAL_NAME_BYTES + 1));
    assert_invalid(command.validated(), "name_prefix exceeds 248 UTF-8 bytes");
}

#[test]
fn android_scan_tuning_preserves_the_full_report_delay_range() {
    for delay in [0, 1, 5_000, 5_001, 60_000, 1 << 31, u32::MAX] {
        let command = StartScanCommand {
            command_id: CommandId { value: 1 },
            scan_session_id: ScanSessionId { value: 2 },
            options: ScanOptions {
                android: Some(AndroidScanOptions {
                    scan_mode: Some(AndroidScanMode::LowPower),
                    phy: Some(AndroidScanPhy::Le2m),
                    report_delay_ms: Some(delay),
                    legacy: Some(false),
                }),
                ..Default::default()
            },
        };
        assert_eq!(command.clone().validated(), Ok(command));
    }
    assert_eq!(MAX_SCAN_REPORT_DELAY_MS, u32::MAX);
}

#[test]
fn manufacturer_data_filter_is_bounded_and_masks_match_their_data() {
    let mut scan = StartScanCommand {
        command_id: CommandId { value: 1 },
        scan_session_id: ScanSessionId { value: 2 },
        options: ScanOptions {
            manufacturer_data: Some(ManufacturerDataFilter {
                company_id: 0x1234,
                data: vec![1, 2],
                mask: Some(vec![0xff, 0x00]),
            }),
            ..ScanOptions::default()
        },
    };
    assert!(scan.clone().validated().is_ok());

    scan.options.manufacturer_data = Some(ManufacturerDataFilter {
        company_id: 0x1234,
        data: vec![1, 2],
        mask: Some(vec![0xff]),
    });
    assert_invalid(
        scan.clone().validated(),
        "manufacturer_data.mask must match data length",
    );

    scan.options.manufacturer_data = Some(ManufacturerDataFilter {
        company_id: 0x1234,
        data: vec![0; MAX_WRITE_VALUE_BYTES + 1],
        mask: None,
    });
    assert_invalid(scan.validated(), "manufacturer_data.data exceeds 512 bytes");
}

#[test]
fn exact_name_must_be_non_empty_and_bounded() {
    for name in [String::new(), "x".repeat(MAX_LOCAL_NAME_BYTES + 1)] {
        let scan = StartScanCommand {
            command_id: CommandId { value: 1 },
            scan_session_id: ScanSessionId { value: 2 },
            options: ScanOptions {
                exact_name: Some(name.clone()),
                ..ScanOptions::default()
            },
        };
        assert!(
            matches!(
                scan.validated(),
                Err(CommandDispatchError::InvalidRequest { .. })
            ),
            "exact_name {name:?} must be rejected"
        );
    }
}

#[test]
fn bond_pin_must_be_numeric_and_bounded() {
    let bond = |pin: Option<&str>| CreateBondCommand {
        command_id: CommandId { value: 1 },
        connection_id: ConnectionId { value: 2 },
        pin: pin.map(str::to_owned),
    };

    assert!(bond(None).validated().is_ok());
    assert!(bond(Some("0")).validated().is_ok());
    assert!(bond(Some("123456")).validated().is_ok());
    assert!(bond(Some(&"9".repeat(16))).validated().is_ok());

    for pin in [
        "".to_owned(),
        "12345678901234567".to_owned(),
        "12a456".to_owned(),
        "12 456".to_owned(),
        "１２３".to_owned(),
    ] {
        assert_invalid(
            bond(Some(&pin)).validated(),
            "pin must be 1 to 16 ASCII digits",
        );
    }
}

#[test]
fn write_value_enforces_wire_guard() {
    let mut write = WriteCharacteristicCommand {
        command_id: CommandId { value: 1 },
        connection_id: ConnectionId { value: 2 },
        gatt_session_id: GattSessionId { value: 3 },
        characteristic_id: GattCharacteristicId { value: 4 },
        value: vec![0; MAX_WRITE_VALUE_BYTES],
        write_type: WriteType::WithResponse,
    };
    assert_eq!(write.clone().validated(), Ok(write.clone()));
    write.value.push(0);
    assert_invalid(
        write.validated(),
        "value contains 513 bytes; maximum is 512",
    );
}

/// The labels are the wire/log vocabulary (Tauri's `CancelView` and the daemon log read them), so
/// a spelling change is a contract change, not a refactor.
#[test]
fn cancellation_outcome_labels_and_acceptance_are_one_stable_contract() {
    let cases = [
        (CancelOutcome::Requested, "requested", true),
        (CancelOutcome::AlreadyTerminal, "already_terminal", false),
        (CancelOutcome::NotInFlight, "not_in_flight", false),
        (CancelOutcome::NotCancellable, "not_cancellable", false),
        (CancelOutcome::OwnerUnavailable, "owner_unavailable", false),
    ];
    for (outcome, label, requested) in cases {
        assert_eq!(outcome.label(), label);
        assert_eq!(outcome.was_requested(), requested);
    }
}
