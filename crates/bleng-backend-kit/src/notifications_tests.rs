//! The CCCD is recognised in both of the forms a platform reports, and nothing else is.

use super::*;

#[test]
fn pending_access_is_scoped_to_the_handle_and_subscription_owner() {
    use crate::lane::OperationLane;
    use bleng_core::{CommandId, ConnectionId, GattSessionId};

    let first = GattCharacteristicId { value: 1 };
    let second = GattCharacteristicId { value: 2 };
    let owner = SubscriptionId { value: 3 };
    let other = SubscriptionId { value: 4 };
    let enable = SetNotificationsCommand {
        command_id: CommandId { value: 1 },
        connection_id: ConnectionId { value: 2 },
        gatt_session_id: GattSessionId { value: 3 },
        characteristic_id: first,
        subscription_id: owner,
        action: NotificationAction::Enable {
            mode: NotificationModeRequest::PlatformDefault,
        },
    };
    let mut lane = OperationLane::new();
    lane.set_active(PendingAccess::Read(first));
    lane.try_push_back(PendingAccess::Transition(second, other))
        .unwrap();
    let pending = || lane.pending().copied();
    for mode in [
        ValueCallbackMode::Exclusive,
        ValueCallbackMode::IndependentSnapshots,
    ] {
        validate_read(mode, first, false, pending()).unwrap();
        assert!(validate_read(mode, second, false, pending()).is_err());
        assert_eq!(
            validate_read(mode, first, true, pending()).is_ok(),
            mode == ValueCallbackMode::IndependentSnapshots
        );
    }
    assert!(validate_subscription(&enable, std::iter::empty(), pending()).is_err());
    lane.take_active();
    let pending = || lane.pending().copied();
    validate_subscription(&enable, std::iter::empty(), pending()).unwrap();
    assert!(
        validate_subscription(
            &SetNotificationsCommand {
                subscription_id: other,
                ..enable
            },
            std::iter::empty(),
            pending()
        )
        .is_err()
    );
    assert!(validate_subscription(&enable, [(second, owner)].into_iter(), pending()).is_err());
    let disable = SetNotificationsCommand {
        action: NotificationAction::Disable,
        ..enable
    };
    assert!(validate_subscription(&disable, [(second, owner)].into_iter(), pending()).is_err());
    validate_subscription(&disable, [(first, owner)].into_iter(), pending()).unwrap();
}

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
