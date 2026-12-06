//! One command failure, and the window-local failures built on top of it.
//!
//! The *model* is not defined here: [`Failure`] is [`bleng_core::OperationFailure`] — the shared
//! projection, which decides the domain, the code and the platform details so a Tauri window, the
//! FFI views and the React Native bridge cannot disagree about what a failure is called.
//! `bleng_core` derives its wire spelling behind the off-by-default `wire` feature, which this
//! adapter enables directly, so this module re-exports the type instead of restating its fields;
//! `the_failure_wire_vocabulary_is_stable` pins the JSON the guest `Failure` interface expects.
//!
//! What the module adds is the vocabulary a *window* owns: an unknown operation id, a second scan, an
//! idle pull, a caller's pull deadline. Those are associated functions on [`FailureExt`] because the
//! type belongs to the host crate — an extension trait can add behaviour where an inherent impl
//! cannot.
//!
//! Transport differs on purpose: RN resolves with a `{ failure }` arm, a Tauri command rejects, and
//! the rejection payload *is* the failure object. The fields are the same.

use std::fmt::Display;

use bleng_core::{FailureDomain, OperationFailure, OperationKind};

/// The one failure model, under the name a window uses.
///
/// This is [`bleng_core::OperationFailure`], not a second shape: the shared serde derive spells it
/// as the guest's `Failure` (`domain`, `code`, `message`, optional `platform`). The adapter adds
/// only window-local failures, through [`FailureExt`].
pub use bleng_core::OperationFailure as Failure;

/// Every command's result type.
pub(crate) type CommandResult<T> = std::result::Result<T, Failure>;

/// The failures a *window* produces on its own, beside the shared projection.
pub(crate) trait FailureExt: Sized {
    /// An engine/lane error, projected by the one shared table.
    fn host(error: impl Into<OperationFailure>) -> Self;

    /// A failed operation terminal, named by the operation's own wire name.
    fn terminal(kind: OperationKind, error: impl Into<OperationFailure>) -> Self;

    /// A projection could not be serialized. The operation's terminal was reached, so this names a
    /// plugin-side fault on the operation path, not a BLE result; `code` says which projection.
    fn encode_failed<E: Display>(kind: OperationKind, error: E) -> Self;

    /// The id is not a submission this window still holds.
    fn unknown_operation(operation: u64) -> Self;

    /// A `wait_*`/`bond_next` asked of a submission of the wrong kind.
    fn wrong_operation(operation: u64, kind: OperationKind, asked: &str) -> Self;

    /// Not a link this window can still hear about: neither live nor ended-but-retained.
    fn unknown_connection(connection: u64) -> Self;

    fn no_scan() -> Self;

    fn scan_active() -> Self;

    fn no_subscription(subscription: u64) -> Self;

    fn no_companion_presence() -> Self;

    fn too_many_submissions() -> Self;

    /// A pull that stayed outstanding past the caller's own budget.
    fn lane_timeout(lane: &str, budget_ms: u64) -> Self;

    fn shutting_down() -> Self;
}

impl FailureExt for Failure {
    fn host(error: impl Into<OperationFailure>) -> Self {
        error.into()
    }

    fn terminal(kind: OperationKind, error: impl Into<OperationFailure>) -> Self {
        prefixed(error.into(), kind)
    }

    fn encode_failed<E: Display>(kind: OperationKind, error: E) -> Self {
        prefixed(Self::operation("encode_failed", error.to_string()), kind)
    }

    fn unknown_operation(operation: u64) -> Self {
        Self::operation(
            "unknown_operation",
            format!("operation {operation} is not pending in this window"),
        )
    }

    fn wrong_operation(operation: u64, kind: OperationKind, asked: &str) -> Self {
        Self::operation(
            "wrong_operation",
            format!("operation {operation} is a {kind} submission, so {asked} cannot answer it"),
        )
    }

    fn unknown_connection(connection: u64) -> Self {
        Self::operation(
            "unknown_connection",
            format!("connection {connection} is not known in this window"),
        )
    }

    fn no_scan() -> Self {
        Self::operation("no_scan", "no scan lane is open in this window")
    }

    fn scan_active() -> Self {
        Self::new(
            FailureDomain::Submission,
            "scan_active",
            "a scan lane is already open in this window; stop it first",
        )
    }

    fn no_subscription(subscription: u64) -> Self {
        Self::operation(
            "no_subscription",
            format!("subscription {subscription} is not open in this window"),
        )
    }

    fn no_companion_presence() -> Self {
        Self::operation(
            "no_companion_presence",
            "no companion-presence lane is open in this window",
        )
    }

    fn too_many_submissions() -> Self {
        Self::new(
            FailureDomain::Submission,
            "too_many_pending_operations",
            "too many pending operations; wait for or cancel earlier submissions first",
        )
    }

    /// The lane is untouched: dropping a pull is cancel-safe, and the next one sees whatever arrived
    /// meanwhile.
    fn lane_timeout(lane: &str, budget_ms: u64) -> Self {
        Self::new(
            FailureDomain::Observation,
            "bleng.timeout",
            format!("no {lane} lane item within {budget_ms} ms"),
        )
    }

    fn shutting_down() -> Self {
        Self::new(
            FailureDomain::Lifecycle,
            "bleng.closed",
            "the BLE owner has been shut down",
        )
    }
}

/// Names the operation a terminal or projection answer failed for, so a window learns *which*
/// request the shared failure belonged to.
fn prefixed(mut failure: Failure, kind: OperationKind) -> Failure {
    failure.message = format!("{kind}: {}", failure.message);
    failure
}
