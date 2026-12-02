//! The client characteristic configuration descriptor, and the one fact every backend needs about it.
//!
//! A subscription is not a flag in the backend: it is a write to this descriptor, and the peer's
//! answer to that write is the terminal. Both platforms therefore have to recognise the descriptor
//! from a UUID the platform reported, and one typo in the constant would silently turn "subscribe"
//! into "write some other descriptor".

/// The canonical UUID of the client characteristic configuration descriptor.
pub const CLIENT_CONFIGURATION_UUID: &str = "00002902-0000-1000-8000-00805f9b34fb";

/// Whether a platform-reported UUID names that descriptor.
///
/// The value is canonicalized first, so a platform that reports a 16-bit form (`2902`) is recognised
/// as well as one that reports the full 128-bit form.
pub fn is_client_configuration(value: &str) -> bool {
    blehub::BluetoothUuid::canonicalize(value)
        .is_some_and(|uuid| uuid.value == CLIENT_CONFIGURATION_UUID)
}

#[cfg(test)]
#[path = "notifications_tests.rs"]
mod tests;
