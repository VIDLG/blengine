//! Unified foreign FFI error (`BlengFfiError`) and shared `OperationFailure` / wait / cancel helpers.

use bleng::failure::{FailureDomain, OperationFailure};
use bleng::lanes::LaneSubmissionError;
use bleng::{BlengError, CancelOutcome, Operation};
use bleng_core::BleEventError;
use thiserror::Error;

/// The single typed failure crossing `bleng-ffi` for operation submission, completion, and observation.
#[derive(Clone, Debug, PartialEq, Eq, Error, uniffi::Error)]
pub enum BlengFfiError {
    #[error("{failure}")]
    Operation { failure: OperationFailure },
}

impl From<OperationFailure> for BlengFfiError {
    fn from(failure: OperationFailure) -> Self {
        Self::Operation { failure }
    }
}

impl From<Box<OperationFailure>> for BlengFfiError {
    fn from(failure: Box<OperationFailure>) -> Self {
        Self::Operation { failure: *failure }
    }
}

pub(crate) trait SubmitError {
    fn into_submission_failure(self) -> Box<OperationFailure>;
}

impl SubmitError for Box<OperationFailure> {
    fn into_submission_failure(self) -> Box<OperationFailure> {
        self
    }
}

impl SubmitError for OperationFailure {
    fn into_submission_failure(self) -> Box<OperationFailure> {
        Box::new(self)
    }
}

impl SubmitError for BlengError {
    fn into_submission_failure(self) -> Box<OperationFailure> {
        Box::new(bleng_failure(FailureDomain::Submission, self))
    }
}

impl SubmitError for LaneSubmissionError {
    fn into_submission_failure(self) -> Box<OperationFailure> {
        Box::new(OperationFailure::from(self))
    }
}

pub(crate) fn busy_failure() -> OperationFailure {
    OperationFailure::new(
        FailureDomain::Lifecycle,
        "central.busy",
        "central lifecycle operation is in progress",
    )
}

pub(crate) fn unavailable_failure() -> OperationFailure {
    OperationFailure::new(
        FailureDomain::Lifecycle,
        "central.unavailable",
        "central is unavailable",
    )
}

pub(crate) fn bleng_failure(domain: FailureDomain, error: BlengError) -> OperationFailure {
    bleng::failure::bleng_failure(domain, error)
}

pub(crate) fn ble_failure(
    domain: FailureDomain,
    path: &str,
    error: BleEventError,
) -> OperationFailure {
    bleng::failure::ble_failure(domain, path, error)
}

const MAX_TIMEOUT_MS: u32 = 86_400_000;

/// Validates a foreign timeout before any operation takes its result slot or installs a pull.
pub(crate) fn validate_timeout(timeout_ms: u32) -> Result<u64, BlengFfiError> {
    if !(1..=MAX_TIMEOUT_MS).contains(&timeout_ms) {
        return Err(BlengFfiError::from(OperationFailure::input(
            "invalid_timeout",
            "timeout must be an integer between 1 ms and 24 hours",
        )));
    }
    Ok(u64::from(timeout_ms))
}

pub(crate) async fn wait_unit(
    operation: &Operation<()>,
    timeout_ms: u32,
) -> Result<(), BlengFfiError> {
    let timeout_ms = validate_timeout(timeout_ms)?;
    operation
        .wait(timeout_ms)
        .await
        .map_err(|error| BlengFfiError::from(bleng_failure(FailureDomain::Operation, error)))
}

pub(crate) async fn wait_value<T: Send + 'static>(
    operation: &Operation<T>,
    timeout_ms: u32,
) -> Result<T, BlengFfiError> {
    let timeout_ms = validate_timeout(timeout_ms)?;
    operation
        .wait(timeout_ms)
        .await
        .map_err(|error| BlengFfiError::from(bleng_failure(FailureDomain::Operation, error)))
}

pub(crate) async fn cancel_op<T: Send + 'static>(
    operation: &Operation<T>,
) -> Result<CancelOutcome, BlengFfiError> {
    operation
        .cancel()
        .await
        .map_err(|error| BlengFfiError::from(bleng_failure(FailureDomain::Operation, error)))
}

#[cfg(test)]
#[path = "tests/failure.rs"]
mod tests;
