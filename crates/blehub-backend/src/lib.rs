//! Infrastructure every `blehub::BleBackend` implementation needs and none of them should re-derive.
//!
//! What belongs here: the rules that are identical whatever the platform API looks like — one timer
//! thread whose shutdown cannot hang, the scan predicates a platform cannot express natively, the
//! identity and attribute-id spaces that must never reuse a value, and the one shape a command's
//! terminal and its refusals have.
//!
//! What deliberately stays in `platforms/`: state structures, native handles, delegate/callback
//! plumbing, error-name tables (a `CBATTErrorDomain` string and an Android status integer are
//! different facts, not two spellings of one), and the per-link operation lane — its operation type
//! carries native handles and its retirement is driven by each platform's own callbacks.
//!
//! A divergence that looks like duplication is not extracted. `RequireIndication` is the standing
//! example: CoreBluetooth cannot ask for indications on a characteristic that also advertises
//! notifications, while Android may pick either mode, so the two backends answer that request
//! differently **on purpose**.
//!
//! This crate owns no contract, adds no snapshot and is not in the freeze tier.

pub mod identity;
pub mod ids;
pub mod notifications;
pub mod scan;
pub mod shared;
pub mod timer;

/// The one watchdog budget both platform backends use, so expiry means the same thing on each.
pub const DEFAULT_IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

pub use blehub::{BleEvent, BleEventError, CommandDispatchError, CommandId};

/// One command's terminal, in the only shape a backend publishes.
pub fn command_completed(command: CommandId, error: Option<BleEventError>) -> BleEvent {
    BleEvent::CommandCompleted {
        command_id: command,
        error,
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
