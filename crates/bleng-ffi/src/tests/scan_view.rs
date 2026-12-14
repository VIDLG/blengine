use super::*;
use std::sync::{Arc, Weak};

#[test]
fn peripheral_identity_compares_owner_and_numeric_id() {
    let old = Arc::new(CentralPeripheral {
        central: Weak::new(),
        owner_id: 1,
        id: 17.into(),
        local_name: None,
    });
    let same = Arc::new(CentralPeripheral {
        central: Weak::new(),
        owner_id: 1,
        id: 17.into(),
        local_name: None,
    });
    assert!(old.same_peripheral(same));
    assert!(!old.same_peripheral(Arc::new(CentralPeripheral {
        central: Weak::new(),
        owner_id: 1,
        id: 18.into(),
        local_name: None,
    })));
    assert!(!old.same_peripheral(Arc::new(CentralPeripheral {
        central: Weak::new(),
        owner_id: 2,
        id: 17.into(),
        local_name: None,
    })));
}

#[test]
fn peripheral_local_name_is_the_advertisement_name_and_absent_when_unknown() {
    let named = CentralPeripheral {
        central: Weak::new(),
        owner_id: 1,
        id: 17.into(),
        local_name: Some("Sensor Peripheral".to_owned()),
    };
    assert_eq!(named.local_name().as_deref(), Some("Sensor Peripheral"));
    let adopted = CentralPeripheral {
        central: Weak::new(),
        owner_id: 1,
        id: 18.into(),
        local_name: None,
    };
    assert_eq!(adopted.local_name(), None);
}

#[test]
fn options_canonicalize_only_contract_filters_and_accept_company_endpoints() {
    for company_id in [None, Some(0), Some(u16::MAX)] {
        let options = ScanOptions {
            android: None,
            service_uuids: vec![
                BluetoothUuid {
                    value: "180d".to_owned(),
                },
                BluetoothUuid {
                    value: "12345678".to_owned(),
                },
            ],
            name_prefix: Some("é".repeat(124)),
            exact_name: None,
            company_id,
            min_rssi: None,
            manufacturer_data: None,
            allow_duplicates: true,
        }
        .validated()
        .unwrap();
        assert_eq!(options.company_id, company_id);
        assert_eq!(
            options.service_uuids[0],
            BluetoothUuid::canonicalize("180d").unwrap()
        );
        assert_eq!(
            options.service_uuids[1],
            BluetoothUuid::canonicalize("12345678").unwrap()
        );
        assert!(options.allow_duplicates);
    }
}

#[test]
fn android_scan_tuning_round_trips_unsigned_report_delays_through_uniffi() {
    for report_delay_ms in [None, Some(0), Some(5_001), Some(1 << 31), Some(u32::MAX)] {
        let android = bleng_core::AndroidScanOptions {
            scan_mode: Some(bleng_core::AndroidScanMode::LowLatency),
            phy: Some(bleng_core::AndroidScanPhy::Le1m),
            report_delay_ms,
            legacy: Some(false),
        };
        let options = ScanOptions {
            android: Some(android),
            ..Default::default()
        };
        let buffer = <ScanOptions as uniffi::Lower<crate::UniFfiTag>>::lower(options);
        let lifted = <ScanOptions as uniffi::Lift<crate::UniFfiTag>>::try_lift(buffer).unwrap();
        assert_eq!(lifted.validated().unwrap().android, Some(android));
    }
}
