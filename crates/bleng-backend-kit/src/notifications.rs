//! Subscription admission, mode selection and client characteristic configuration.
//!
//! A subscription is not a flag in the backend: it is a write to this descriptor, and the peer's
//! answer to that write is the terminal. Both platforms therefore have to recognise the descriptor
//! from a UUID the platform reported, and one typo in the constant would silently turn "subscribe"
//! into "write some other descriptor".

use bleng_core::{
    CharacteristicProperties, CommandDispatchError, GattAccess, GattActivity, GattCharacteristicId,
    NotificationAction, NotificationMode, NotificationModeRequest, SetNotificationsCommand,
    SubscriptionId, ValueCallbackMode, WriteType,
};

use crate::invalid_state;

/// Only these operations can conflict on the shared characteristic value callback.
/// Project them from the live lane under the link lock so cancellation immediately frees the target.
#[derive(Clone, Copy, Debug)]
pub enum PendingAccess {
    Read(GattCharacteristicId),
    Transition(GattCharacteristicId, SubscriptionId),
}

/// Only independently identified snapshots can overlap a stable subscription.
pub fn validate_read(
    mode: ValueCallbackMode,
    characteristic: GattCharacteristicId,
    subscribed: bool,
    mut pending: impl Iterator<Item = PendingAccess>,
) -> Result<(), CommandDispatchError> {
    let access = GattAccess::Read(mode);
    if (subscribed && access.conflicts_with(GattActivity::Subscribed))
        || (access.conflicts_with(GattActivity::Transitioning)
            && pending
                .any(|op| matches!(op, PendingAccess::Transition(id, _) if id == characteristic)))
    {
        return Err(invalid_state("read and subscription lifecycle overlap"));
    }
    Ok(())
}

/// Validate against the current session's routes and both active and queued operations.
pub fn validate_subscription(
    command: &SetNotificationsCommand,
    mut active: impl Iterator<Item = (GattCharacteristicId, SubscriptionId)>,
    mut pending: impl Iterator<Item = PendingAccess>,
) -> Result<(), CommandDispatchError> {
    let target = command.characteristic_id;
    let subscription = command.subscription_id;
    let access = match command.action {
        NotificationAction::Enable { .. } => {
            if active.any(|(id, owner)| id == target || owner == subscription) {
                return Err(invalid_state("subscription is already active"));
            }
            GattAccess::EnableNotifications
        }
        NotificationAction::Disable => {
            if !active.any(|route| route == (target, subscription)) {
                return Err(invalid_state("subscription is not active"));
            }
            GattAccess::DisableNotifications
        }
    };
    if pending.any(|op| match op {
        PendingAccess::Read(id) => id == target && access.conflicts_with(GattActivity::Reading),
        PendingAccess::Transition(id, owner) => {
            owner == subscription
                || (id == target && access.conflicts_with(GattActivity::Transitioning))
        }
    }) {
        return Err(invalid_state(
            "a read or subscription transition is pending",
        ));
    }
    Ok(())
}

/// The canonical UUID of the client characteristic configuration descriptor.
pub const CLIENT_CONFIGURATION_UUID: &str = "00002902-0000-1000-8000-00805f9b34fb";

/// Whether a platform-reported UUID names that descriptor.
///
/// The value is canonicalized first, so a platform that reports a 16-bit form (`2902`) is recognised
/// as well as one that reports the full 128-bit form.
pub fn is_client_configuration(value: &str) -> bool {
    bleng_core::BluetoothUuid::canonicalize(value)
        .is_some_and(|uuid| uuid.value == CLIENT_CONFIGURATION_UUID)
}

/// Validates that a characteristic advertises the property required for one write type.
pub fn validate_write_type(
    write_type: WriteType,
    properties: CharacteristicProperties,
) -> Result<(), CommandDispatchError> {
    match write_type {
        WriteType::WithResponse if !properties.writable_with_response => {
            Err(CommandDispatchError::InvalidRequest {
                detail: "characteristic does not advertise the Write property".to_owned(),
            })
        }
        WriteType::WithoutResponse if !properties.writable_without_response => {
            Err(CommandDispatchError::InvalidRequest {
                detail: "characteristic does not advertise the WriteWithoutResponse property"
                    .to_owned(),
            })
        }
        _ => Ok(()),
    }
}

/// Resolves the notification/indication mode for a characteristic.
///
/// Set `exclusive_indication = true` on platforms (such as CoreBluetooth) that cannot ask for
/// indications when a characteristic also advertises notifications.
pub fn select_notification_mode(
    request: NotificationModeRequest,
    properties: CharacteristicProperties,
    exclusive_indication: bool,
) -> Result<NotificationMode, &'static str> {
    match request {
        NotificationModeRequest::PlatformDefault if properties.notifiable => {
            Ok(NotificationMode::Notification)
        }
        NotificationModeRequest::PlatformDefault if properties.indicatable => {
            Ok(NotificationMode::Indication)
        }
        NotificationModeRequest::PlatformDefault => {
            Err("characteristic supports neither notification nor indication")
        }
        NotificationModeRequest::RequireNotification if properties.notifiable => {
            Ok(NotificationMode::Notification)
        }
        NotificationModeRequest::RequireNotification => {
            Err("characteristic does not advertise the Notify property")
        }
        NotificationModeRequest::RequireIndication
            if properties.indicatable && (!exclusive_indication || !properties.notifiable) =>
        {
            Ok(NotificationMode::Indication)
        }
        NotificationModeRequest::RequireIndication if properties.indicatable => {
            Err("backend cannot force Indication on a characteristic that also advertises Notify")
        }
        NotificationModeRequest::RequireIndication => {
            Err("characteristic does not advertise the Indicate property")
        }
    }
}

#[cfg(test)]
#[path = "notifications_tests.rs"]
mod tests;
