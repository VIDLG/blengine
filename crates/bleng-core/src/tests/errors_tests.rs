use super::*;

fn error(details: Option<PlatformErrorDetails>) -> BleEventError {
    BleEventError {
        category: BleErrorCategory::Protocol,
        message: "CoreBluetooth characteristic write with response failed".to_owned(),
        platform_details: details.map(Box::new),
    }
}

#[test]
fn platform_identity_keeps_the_att_code() {
    let formatted = error(Some(PlatformErrorDetails {
        platform: Platform::Apple,
        code: Some("13".to_owned()),
        name: Some("CBATTErrorDomain".to_owned()),
        message: Some("The value's length is invalid.".to_owned()),
        status: Some(13),
        att_code: Some(13),
    }))
    .to_string();

    assert_eq!(
        formatted,
        "Protocol: CoreBluetooth characteristic write with response failed \
         [Apple CBATTErrorDomain/13, att 13]"
    );
}

#[test]
fn platform_identity_falls_back_to_the_numeric_status() {
    let formatted = error(Some(PlatformErrorDetails {
        platform: Platform::Android,
        code: None,
        name: None,
        message: None,
        status: Some(-2147483648),
        att_code: None,
    }))
    .to_string();

    assert!(formatted.ends_with(" [Android status -2147483648]"));
}

#[test]
fn bare_or_absent_details_add_nothing() {
    let bare = error(Some(PlatformErrorDetails {
        platform: Platform::Apple,
        code: None,
        name: None,
        message: None,
        status: None,
        att_code: None,
    }));

    assert_eq!(
        bare.to_string(),
        "Protocol: CoreBluetooth characteristic write with response failed"
    );
    assert_eq!(error(None).to_string(), bare.to_string());
}
