//! Typed identities use the full `u64` wire range, including zero. They are not
//! collection indices or native ATT handles; narrowing them would shorten the
//! non-reusing allocator's lifetime, and `usize` would make the wire width
//! platform-dependent.
//!
//! Rust callers use `From<u64>` and `Into<u64>` at allocator/projection boundaries.
//! These conversions preserve numbers only, not identity scope or lifecycle validity.
//!
//! With the `wire` feature the id crosses text as a canonical decimal string (no sign, no
//! redundant leading zeros), not a JSON number: `u64` in JSON is a hazard in every JavaScript
//! runtime.
//!
//! The records are written out rather than macro-generated: the reviewed Rust API snapshot is a
//! source-level extraction, and an item a macro expands is an item the snapshot cannot see.

use std::fmt;

const BLUETOOTH_BASE_UUID_SUFFIX: &str = "-0000-1000-8000-00805f9b34fb";

/// Parses a canonical base-10 unsigned 64-bit integer: `"0"`, or `[1-9][0-9]*` within `u64`.
///
/// Rejects signs (`"+1"`), whitespace, and redundant leading zeros (`"01"`) so every wire/FFI id
/// has a single round-tripping text representation.
pub fn parse_canonical_u64(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || (bytes.len() > 1 && bytes[0] == b'0') {
        return None;
    }
    if !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    text.parse().ok()
}

/// FFI-safe textual Bluetooth UUID.
///
/// Command inputs may use supported short forms. `bleng-core` canonicalizes them to
/// lowercase hyphenated 128-bit form before dispatching to a backend.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(type = "string"))]
pub struct BluetoothUuid {
    pub value: String,
}

impl fmt::Display for BluetoothUuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.value)
    }
}

impl BluetoothUuid {
    /// Converts 16-bit, 32-bit, simple 128-bit, or hyphenated 128-bit Bluetooth
    /// UUID text to lowercase hyphenated 128-bit form.
    pub fn canonicalize(value: &str) -> Option<Self> {
        let parsed = match value.len() {
            4 if value.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
                let mut buf = [0u8; 36];
                buf[..4].copy_from_slice(b"0000");
                buf[4..8].copy_from_slice(value.as_bytes());
                buf[8..].copy_from_slice(BLUETOOTH_BASE_UUID_SUFFIX.as_bytes());
                uuid::Uuid::parse_str(std::str::from_utf8(&buf).ok()?).ok()?
            }
            8 if value.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
                let mut buf = [0u8; 36];
                buf[..8].copy_from_slice(value.as_bytes());
                buf[8..].copy_from_slice(BLUETOOTH_BASE_UUID_SUFFIX.as_bytes());
                uuid::Uuid::parse_str(std::str::from_utf8(&buf).ok()?).ok()?
            }
            32 | 36 => uuid::Uuid::parse_str(value).ok()?,
            _ => return None,
        };
        Some(Self {
            value: parsed.hyphenated().to_string(),
        })
    }

    pub(crate) fn is_canonical(&self) -> bool {
        let bytes = self.value.as_bytes();
        bytes.len() == 36
            && bytes.iter().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    *byte == b'-'
                } else {
                    matches!(byte, b'0'..=b'9' | b'a'..=b'f')
                }
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CommandId {
    pub value: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScanSessionId {
    pub value: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PeripheralId {
    pub value: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ConnectionId {
    pub value: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GattSessionId {
    pub value: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(type = "string"))]
pub struct GattServiceId {
    pub value: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(type = "string"))]
pub struct GattCharacteristicId {
    pub value: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(type = "string"))]
pub struct GattDescriptorId {
    pub value: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SubscriptionId {
    pub value: u64,
}

macro_rules! impl_u64_id {
    ($($id:ident),* $(,)?) => {
        $(
            impl From<u64> for $id {
                fn from(value: u64) -> Self {
                    Self { value }
                }
            }

            impl From<$id> for u64 {
                fn from(id: $id) -> Self {
                    id.value
                }
            }

            impl fmt::Display for $id {
                fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    fmt::Display::fmt(&self.value, f)
                }
            }
        )*
    };
}

impl_u64_id!(
    CommandId,
    ScanSessionId,
    PeripheralId,
    ConnectionId,
    GattSessionId,
    GattServiceId,
    GattCharacteristicId,
    GattDescriptorId,
    SubscriptionId,
);

#[cfg(feature = "wire")]
mod wire {
    use std::fmt;

    use serde::de::{self, Visitor};

    use super::{
        BluetoothUuid, CommandId, ConnectionId, GattCharacteristicId, GattDescriptorId,
        GattServiceId, GattSessionId, PeripheralId, ScanSessionId, SubscriptionId,
        parse_canonical_u64,
    };

    /// Ids cross text as canonical decimal strings (`"0"`, `"42"`, …) without allocating a
    /// temporary `String` on deserialization.
    macro_rules! decimal_id {
        ($($id:ident),* $(,)?) => {
            $(
                impl serde::Serialize for $id {
                    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                        serializer.collect_str(&self.value)
                    }
                }

                impl<'de> serde::Deserialize<'de> for $id {
                    fn deserialize<D: serde::Deserializer<'de>>(
                        deserializer: D,
                    ) -> Result<Self, D::Error> {
                        struct DecimalIdVisitor;

                        impl Visitor<'_> for DecimalIdVisitor {
                            type Value = $id;

                            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                                write!(formatter, "a canonical decimal {} string", stringify!($id))
                            }

                            fn visit_str<E: de::Error>(self, text: &str) -> Result<Self::Value, E> {
                                parse_canonical_u64(text)
                                    .map(|value| $id { value })
                                    .ok_or_else(|| {
                                        E::custom(format!(
                                            "`{text}` is not a canonical decimal {}",
                                            stringify!($id)
                                        ))
                                    })
                            }
                        }

                        deserializer.deserialize_str(DecimalIdVisitor)
                    }
                }
            )*
        };
    }

    decimal_id!(
        CommandId,
        ScanSessionId,
        PeripheralId,
        ConnectionId,
        GattSessionId,
        GattServiceId,
        GattCharacteristicId,
        GattDescriptorId,
        SubscriptionId,
    );

    impl serde::Serialize for BluetoothUuid {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_str(&self.value)
        }
    }

    impl<'de> serde::Deserialize<'de> for BluetoothUuid {
        /// Wire text is canonicalized on the way in (short forms expanded, lowercase hyphenated)
        /// via a zero-copy `Visitor` without an intermediate `String` allocation.
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct BluetoothUuidVisitor;

            impl Visitor<'_> for BluetoothUuidVisitor {
                type Value = BluetoothUuid;

                fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                    formatter.write_str("a Bluetooth UUID string")
                }

                fn visit_str<E: de::Error>(self, text: &str) -> Result<Self::Value, E> {
                    BluetoothUuid::canonicalize(text)
                        .ok_or_else(|| E::custom(format!("`{text}` is not a Bluetooth UUID")))
                }
            }

            deserializer.deserialize_str(BluetoothUuidVisitor)
        }
    }
}

#[cfg(test)]
#[path = "../tests/ids_tests.rs"]
mod tests;
