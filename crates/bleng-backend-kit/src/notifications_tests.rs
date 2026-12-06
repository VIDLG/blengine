//! The CCCD is recognised in both of the forms a platform reports, and nothing else is.

use super::*;

#[test]
fn the_full_form_is_recognised_in_any_case() {
    assert!(is_client_configuration(CLIENT_CONFIGURATION_UUID));
    assert!(is_client_configuration(
        "00002902-0000-1000-8000-00805F9B34FB"
    ));
}

#[test]
fn a_short_form_is_canonicalized_before_comparing() {
    // Android's seam reports lowercase hyphenated values, but the canonicalizer accepts both.
    assert!(is_client_configuration("2902"));
}

#[test]
fn a_neighbouring_descriptor_is_not_the_cccd() {
    // `0x2901` is the characteristic user description: one digit away and entirely different.
    assert!(!is_client_configuration(
        "00002901-0000-1000-8000-00805f9b34fb"
    ));
    assert!(!is_client_configuration(""));
    assert!(!is_client_configuration("not-a-uuid"));
}

#[test]
fn exclusive_indication_rejection_uses_platform_neutral_wording() {
    let both = CharacteristicProperties {
        readable: false,
        writable_with_response: false,
        writable_without_response: false,
        notifiable: true,
        indicatable: true,
    };
    let error = select_notification_mode(NotificationModeRequest::RequireIndication, both, true)
        .expect_err("exclusive indication refuses dual Notify+Indicate");
    assert!(!error.contains("CoreBluetooth"));
    assert_eq!(
        error,
        "backend cannot force Indication on a characteristic that also advertises Notify"
    );
}
