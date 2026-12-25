//! Infrastructure every `bleng_core::BleBackend` implementation needs and none of them should re-derive.
//!
//! What belongs here: the rules that are identical whatever the platform API looks like — one timer
//! thread whose shutdown cannot hang, the scan predicates and lifecycle tracking, the per-link
//! serialized operation lane, single-backend-per-process leases, the identity and attribute-id
//! spaces that must never reuse a value, and the one shape a command's terminal and its refusals
//! have.
//!
//! What deliberately stays in `backends/`: native handles, delegate/callback plumbing, and
//! error-name tables (a `CBATTErrorDomain` string and an Android status integer are different
//! facts, not two spellings of one).
//!
//! A divergence that looks like duplication is not extracted. `RequireIndication` is the standing
//! example: CoreBluetooth cannot ask for indications on a characteristic that also advertises
//! notifications, while Android may pick either mode, so the two backends answer that request
//! differently **on purpose**.
//!
//! This crate owns no contract, adds no snapshot and is not in the freeze tier.

#![deny(unsafe_code)]

pub mod identity;
pub mod ids;
pub mod lane;
pub mod lease;
pub mod notifications;
pub mod scan;
pub mod shared;
pub mod timer;

/// The one watchdog budget both platform backends use, so expiry means the same thing on each.
pub const DEFAULT_IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

pub use bleng_core::{
    BleErrorCategory, BleEvent, BleEventError, CommandDispatchError, CommandId, ConnectionId,
    ConnectionState, ConnectionStateResult,
};

/// One command's terminal, in the only shape a backend publishes.
pub fn command_completed(command: CommandId, error: Option<BleEventError>) -> BleEvent {
    BleEvent::CommandCompleted {
        command_id: command,
        error,
    }
}

/// Emits the canonical failed-connect pair (`ConnectionStateChanged(Err)` + `CommandCompleted(Err)`).
pub fn push_connect_failed(
    events: &mut Vec<BleEvent>,
    command_id: CommandId,
    connection_id: ConnectionId,
    error: BleEventError,
) {
    events.push(BleEvent::ConnectionStateChanged {
        command_id: Some(command_id),
        connection_id,
        result: ConnectionStateResult::Err {
            error: error.clone(),
        },
    });
    events.push(command_completed(command_id, Some(error)));
}

/// Emits the canonical successful-disconnect pair (`ConnectionStateChanged(Disconnected)` + `CommandCompleted(Ok)`).
pub fn push_disconnect_succeeded(
    events: &mut Vec<BleEvent>,
    command_id: CommandId,
    connection_id: ConnectionId,
) {
    events.push(BleEvent::ConnectionStateChanged {
        command_id: Some(command_id),
        connection_id,
        result: ConnectionStateResult::Ok {
            state: ConnectionState::Disconnected,
        },
    });
    events.push(command_completed(command_id, None));
}

/// Emits the canonical failed-disconnect pair (`ConnectionStateChanged(Err)` + `CommandCompleted(Err)`).
pub fn push_disconnect_failed(
    events: &mut Vec<BleEvent>,
    command_id: CommandId,
    connection_id: ConnectionId,
    error: BleEventError,
) {
    events.push(BleEvent::ConnectionStateChanged {
        command_id: Some(command_id),
        connection_id,
        result: ConnectionStateResult::Err {
            error: error.clone(),
        },
    });
    events.push(command_completed(command_id, Some(error)));
}

/// A local (non-platform-code) canonical event error.
pub fn event_error(category: BleErrorCategory, message: impl Into<String>) -> BleEventError {
    BleEventError {
        category,
        message: message.into(),
        platform_details: None,
    }
}

/// A command that named state this backend does not have.
pub fn invalid_state(detail: &str) -> CommandDispatchError {
    CommandDispatchError::InvalidState {
        detail: detail.to_owned(),
    }
}

/// A capability this backend cannot serve, named in the refusal.
pub fn not_supported(detail: &str) -> CommandDispatchError {
    CommandDispatchError::NotSupported {
        detail: detail.to_owned(),
    }
}

/// Classifies a Bluetooth Core Spec Vol 3 Part F ATT error code (`0x01..=0x7F`) into a canonical
/// [`BleErrorCategory`], returning `fallback` for uncategorized or application-defined ATT codes.
pub fn att_error_category(att_code: i32, fallback: BleErrorCategory) -> BleErrorCategory {
    match att_code {
        0x06 => BleErrorCategory::NotSupported,
        0x05 | 0x08 | 0x0c | 0x0f => BleErrorCategory::Permission,
        0x01 | 0x02 | 0x03 | 0x04 | 0x07 | 0x0a | 0x0b | 0x0d | 0x10 => BleErrorCategory::Protocol,
        _ => fallback,
    }
}

/// Canonical diagnostic resource counters reported by `BleBackend::active_resource_counts`.
pub fn resource_counts(
    callbacks: u64,
    connections: u64,
    peripherals: u64,
    pending_io: u64,
) -> Vec<(String, u64)> {
    vec![
        ("callbacks".to_owned(), callbacks),
        ("connections".to_owned(), connections),
        ("peripherals".to_owned(), peripherals),
        ("pending_io".to_owned(), pending_io),
    ]
}
