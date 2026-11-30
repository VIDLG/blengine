//! The UniFFI view of the shared failure projection.
//!
//! The *table* lives in [`crate::failure`] — one row per error variant, shared with `bleng-host` and
//! with a product adapter (the Tauri plugin serializes the same fields). This module only adds what
//! the foreign image needs: the `uniffi::Record`/`uniffi::Enum` spellings, the domain conversion,
//! and the two helpers that exist purely for the bindings (`normalize_timeout`, `cancel_result_from`).
//!
//! Keeping the split here rather than duplicating the mapping is what makes "the RN bridge and a
//! Rust host agree on a code" a build-time fact instead of a convention.
//!
//! ## One answer per record (the signed D5 encoding)
//!
//! Every outcome record is `{ <payload>: Option<...>, failure: Option<ForeignOperationFailure> }`;
//! a stream observation carries `value`/`ended`/`advertisement`/`snapshot`/`presence` arms instead
//! of one payload. D5 signed "an absent field *is* the branch", so the record stays flat and no
//! discriminant is added: **exactly one arm is present**.
//!
//! The invariant is enforced where it is checkable. Every native bridge matches the pair and maps
//! an impossible combination — two arms, or none — to a typed `bridgeFailure`, so a defect cannot
//! become a silent success or a leaked handle: `HybridBlengGatt.swift`,
//! `HybridBlengConnection.swift`, `HybridBlengGatt.kt`, `HybridBlengConnection.kt`. On the Rust
//! side each record builds its refused arm through that record's single `failed()` constructor,
//! which keeps the payload `None` by construction; the accepted arm is a plain literal with
//! `failure: None`.

use blehub::{BleEventError, PlatformErrorDetails};
use bleng::{BlengError, CancelOutcome};

use crate::{FailureDomain, OperationFailure, SupervisorOperationError};

/// Where in the operation path a failure was observed. This is a view projection, not a new
/// runtime taxonomy: every variant maps from an existing Rust error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ForeignOperationFailureDomain {
    Input,
    Submission,
    Operation,
    Observation,
    Delivery,
    Lifecycle,
}

/// Identity-free product failure for a native operation view.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ForeignOperationFailure {
    pub domain: ForeignOperationFailureDomain,
    pub code: String,
    pub message: String,
    pub platform_details: Option<PlatformErrorDetails>,
}

impl ForeignOperationFailure {
    pub(super) fn new(domain: ForeignOperationFailureDomain, code: &str, message: &str) -> Self {
        Self {
            domain,
            code: code.to_owned(),
            message: message.to_owned(),
            platform_details: None,
        }
    }

    pub(super) fn input(code: &str, message: &str) -> Self {
        Self::new(ForeignOperationFailureDomain::Input, code, message)
    }
}

impl From<FailureDomain> for ForeignOperationFailureDomain {
    fn from(domain: FailureDomain) -> Self {
        match domain {
            FailureDomain::Input => Self::Input,
            FailureDomain::Submission => Self::Submission,
            FailureDomain::Operation => Self::Operation,
            FailureDomain::Observation => Self::Observation,
            FailureDomain::Delivery => Self::Delivery,
            FailureDomain::Lifecycle => Self::Lifecycle,
        }
    }
}

impl From<ForeignOperationFailureDomain> for FailureDomain {
    fn from(domain: ForeignOperationFailureDomain) -> Self {
        match domain {
            ForeignOperationFailureDomain::Input => Self::Input,
            ForeignOperationFailureDomain::Submission => Self::Submission,
            ForeignOperationFailureDomain::Operation => Self::Operation,
            ForeignOperationFailureDomain::Observation => Self::Observation,
            ForeignOperationFailureDomain::Delivery => Self::Delivery,
            ForeignOperationFailureDomain::Lifecycle => Self::Lifecycle,
        }
    }
}

impl From<OperationFailure> for ForeignOperationFailure {
    fn from(failure: OperationFailure) -> Self {
        Self {
            domain: failure.domain.into(),
            code: failure.code,
            message: failure.message,
            platform_details: failure.platform_details,
        }
    }
}

/// One BLeng failure in the domain of the boundary that observed it.
pub(super) fn bleng_failure(
    domain: ForeignOperationFailureDomain,
    error: BlengError,
) -> ForeignOperationFailure {
    crate::failure::bleng_failure(domain.into(), error).into()
}

/// A BLE operation terminal, coded by the contract's own error category.
pub(super) fn ble_failure(
    domain: ForeignOperationFailureDomain,
    path: &str,
    error: BleEventError,
) -> ForeignOperationFailure {
    crate::failure::ble_failure(domain.into(), path, error).into()
}

/// Validates a foreign timeout before any operation takes its result slot or installs a pull.
///
/// `f64` is the foreign spelling of a budget (Kotlin `Double`, JS `number`), so this is the one
/// conversion into the `u64` milliseconds every wait takes. Every exported method whose signature
/// contains `timeout_ms: f64` must call it first; `tools/test_api_snapshots.py` scans the FFI source
/// for a method that does not, because a raw `as u64` would silently turn `NaN`/negative into 0 ms
/// and a huge value into a saturated budget.
pub(super) fn normalize_timeout(value: f64) -> Result<u64, Box<ForeignOperationFailure>> {
    // u64::MAX rounds up to 2^64 as f64. Reject that exclusive upper bound before casting.
    // Integral values (including zero/over-24h) then use the original u64 validation.
    if !value.is_finite() || value.fract() != 0.0 || value < 0.0 || value >= u64::MAX as f64 {
        return Err(Box::new(ForeignOperationFailure::input(
            "invalid_timeout",
            "timeout must be an integer between 1 ms and 24 hours",
        )));
    }
    Ok(value as u64)
}

/// Receipt for one bounded operation control step. An absent failure is this call's success, not
/// remote delivery, native teardown or rollback.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ForeignOperationCommandResult {
    pub failure: Option<ForeignOperationFailure>,
}

impl ForeignOperationCommandResult {
    pub(super) fn from_failure(failure: Option<ForeignOperationFailure>) -> Self {
        Self { failure }
    }
}

/// The typed answer to one cancellation request.
///
/// `Outcome` is the answer — including "already finished" and "nothing in flight" — and `Failed`
/// is a real fault. Keeping them in one enum is what stops a normal negative from being read as a
/// failure by a foreign caller.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ForeignCancelResult {
    Outcome { outcome: CancelOutcome },
    Failed { failure: ForeignOperationFailure },
}

/// Maps a BLeng cancellation answer onto the foreign cancellation receipt.
pub(super) fn cancel_result_from(result: Result<CancelOutcome, BlengError>) -> ForeignCancelResult {
    match result {
        Ok(outcome) => ForeignCancelResult::Outcome { outcome },
        Err(error) => ForeignCancelResult::Failed {
            failure: bleng_failure(ForeignOperationFailureDomain::Operation, error),
        },
    }
}

// Only internal Result errors are boxed; the fixed foreign DTO layout stays unchanged.
impl From<SupervisorOperationError> for Box<ForeignOperationFailure> {
    fn from(error: SupervisorOperationError) -> Self {
        Box::new(ForeignOperationFailure::from(OperationFailure::from(error)))
    }
}

impl From<SupervisorOperationError> for ForeignOperationFailure {
    fn from(error: SupervisorOperationError) -> Self {
        OperationFailure::from(error).into()
    }
}

#[cfg(test)]
#[path = "tests/failure.rs"]
mod tests;
