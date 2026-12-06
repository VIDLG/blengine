use super::*;

#[test]
fn canonicalizes_supported_bluetooth_uuid_forms() {
    let expected = Some(BluetoothUuid {
        value: "0000180d-0000-1000-8000-00805f9b34fb".to_owned(),
    });
    for value in [
        "180D",
        "0000180d",
        "0000180D00001000800000805F9B34FB",
        "0000180D-0000-1000-8000-00805F9B34FB",
    ] {
        assert_eq!(BluetoothUuid::canonicalize(value), expected);
    }
    for value in ["", "0x180D", "180", "not-a-uuid"] {
        assert_eq!(BluetoothUuid::canonicalize(value), None);
    }
}

#[test]
fn is_canonical_accepts_only_lowercase_hyphenated_128_bit_uuids() {
    assert!(
        BluetoothUuid {
            value: "0000180d-0000-1000-8000-00805f9b34fb".to_owned(),
        }
        .is_canonical()
    );
    for value in [
        "180d",
        "0000180D-0000-1000-8000-00805f9b34fb",
        "0000180d00001000800000805f9b34fb",
        "0000180d-0000-1000-8000-00805f9b34fg",
        "0000180d0000-1000-8000-00805f9b34fb",
        "",
    ] {
        assert!(
            !BluetoothUuid {
                value: value.to_owned(),
            }
            .is_canonical(),
            "expected {value:?} not to be canonical"
        );
    }
}

#[test]
fn canonical_u64_rejects_signs_and_leading_zeros() {
    assert_eq!(parse_canonical_u64("0"), Some(0));
    assert_eq!(parse_canonical_u64("42"), Some(42));
    assert_eq!(parse_canonical_u64(&u64::MAX.to_string()), Some(u64::MAX));
    for invalid in [
        "",
        "+1",
        "-1",
        "00",
        "01",
        " 1",
        "1 ",
        "18446744073709551616",
    ] {
        assert_eq!(
            parse_canonical_u64(invalid),
            None,
            "expected {invalid:?} to be rejected"
        );
    }
}
