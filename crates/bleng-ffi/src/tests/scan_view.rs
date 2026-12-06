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
        local_name: Some("BleHub Peripheral".to_owned()),
    };
    assert_eq!(named.local_name().as_deref(), Some("BleHub Peripheral"));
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
fn android_scan_tuning_is_bounded_at_the_ffi_boundary() {
    let base = ScanOptions {
        service_uuids: vec![],
        name_prefix: None,
        exact_name: None,
        company_id: None,
        min_rssi: None,
        manufacturer_data: None,
        android: Some(bleng_core::AndroidScanOptions {
            scan_mode: Some(bleng_core::AndroidScanMode::LowLatency),
            phy: Some(bleng_core::AndroidScanPhy::Le1m),
            report_delay_ms: Some(5000),
            legacy: Some(false),
        }),
        allow_duplicates: false,
    };
    let options = base.clone().validated().unwrap();
    let android = options.android.unwrap();
    assert_eq!(android.report_delay_ms, Some(5000));
    assert_eq!(
        android.scan_mode,
        Some(bleng_core::AndroidScanMode::LowLatency)
    );
    assert_eq!(android.phy, Some(bleng_core::AndroidScanPhy::Le1m));

    let mut too_long = base;
    too_long.android = Some(bleng_core::AndroidScanOptions {
        report_delay_ms: Some(5001),
        ..Default::default()
    });
    let failure = too_long
        .validated()
        .map_err(rejected_scan_options)
        .unwrap_err();
    assert_eq!(failure.code, "invalid_scan_options");
    assert!(failure.message.contains("at most 5000"), "{failure:?}");
}
