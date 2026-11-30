//! Codes are control flow, so they are pinned: a rename that reaches a caller must fail here first.

use blehub::CommandDispatchError;
use bleng::BlengError;

use super::{FailureDomain, OperationFailure, bleng_failure, scan_delivery_failure};
use crate::{ScanDeliveryError, SupervisorOperationError};

#[test]
fn a_bleng_terminal_keeps_its_own_code_in_the_domain_that_saw_it() {
    let failure = bleng_failure(FailureDomain::Operation, BlengError::Timeout);
    assert_eq!(failure.domain, FailureDomain::Operation);
    assert_eq!(failure.code, "bleng.timeout");
    assert_eq!(
        failure.to_string(),
        "operation/bleng.timeout: BLeng operation timed out"
    );
}

#[test]
fn a_dispatch_refusal_is_the_react_native_code() {
    let failure = bleng_failure(
        FailureDomain::Submission,
        BlengError::DispatchRejected {
            error: CommandDispatchError::NotSupported {
                detail: "no equivalent".to_owned(),
            },
        },
    );
    assert_eq!(failure.domain, FailureDomain::Submission);
    assert_eq!(failure.code, "bleng.dispatch_rejected.not_supported");
    assert_eq!(failure.message, "no equivalent");
}

#[test]
fn a_supervisor_bleng_error_is_a_submission_failure_not_a_lifecycle_one() {
    let failure = OperationFailure::from(SupervisorOperationError::Bleng {
        error: BlengError::Busy {
            reason: bleng::BlengBusyReason::Scan,
        },
    });
    assert_eq!(failure.domain, FailureDomain::Submission);
    assert_eq!(failure.code, "bleng.busy.scan");
}

#[test]
fn a_second_pull_has_one_name_across_lanes() {
    let scan = scan_delivery_failure(ScanDeliveryError::PullBusy);
    assert_eq!(scan.domain, FailureDomain::Delivery);
    assert_eq!(scan.code, "delivery.pull_busy");
}

#[test]
fn the_domain_names_are_the_shared_vocabulary() {
    assert_eq!(FailureDomain::Input.to_string(), "input");
    assert_eq!(FailureDomain::Submission.to_string(), "submission");
    assert_eq!(FailureDomain::Operation.to_string(), "operation");
    assert_eq!(FailureDomain::Observation.to_string(), "observation");
    assert_eq!(FailureDomain::Delivery.to_string(), "delivery");
    assert_eq!(FailureDomain::Lifecycle.to_string(), "lifecycle");
}

#[test]
fn an_adapter_submission_keeps_the_react_native_codes() {
    let retired = OperationFailure::from(crate::AdapterSubmissionError::OwnerRetired);
    assert_eq!(retired.domain, FailureDomain::Lifecycle);
    assert_eq!(retired.code, "adapter.owner_retired");
    let unavailable = OperationFailure::from(crate::AdapterSubmissionError::Unavailable);
    assert_eq!(unavailable.domain, FailureDomain::Submission);
    assert_eq!(unavailable.code, "adapter.observation_unavailable");
}
