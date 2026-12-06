use bleng_core::CommandDispatchError;

use super::{
    FailureDomain, adapter_submission_failure, bleng_failure,
    companion_presence_submission_failure, connection_lane_failure, notification_delivery_failure,
    scan_delivery_failure,
};
use crate::{
    BlengBusyReason, BlengError,
    lanes::{LaneSubmissionError, NotificationDeliveryError, RetainedLaneError, ScanDeliveryError},
};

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
fn a_dispatch_refusal_keeps_not_supported_code() {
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
fn a_second_pull_has_one_name_across_lanes() {
    assert_eq!(
        scan_delivery_failure(ScanDeliveryError::PullBusy).code,
        "delivery.pull_busy"
    );
    assert_eq!(
        notification_delivery_failure(NotificationDeliveryError::PullBusy).code,
        "delivery.pull_busy"
    );
    assert_eq!(
        connection_lane_failure(RetainedLaneError::Pending).code,
        "delivery.pull_busy"
    );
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
fn adapter_and_presence_submissions_keep_distinct_codes() {
    let retired = adapter_submission_failure(LaneSubmissionError::OwnerRetired);
    assert_eq!(retired.domain, FailureDomain::Lifecycle);
    assert_eq!(retired.code, "adapter.owner_retired");
    let unavailable = adapter_submission_failure(LaneSubmissionError::Unavailable);
    assert_eq!(unavailable.domain, FailureDomain::Submission);
    assert_eq!(unavailable.code, "adapter.observation_unavailable");

    let busy =
        companion_presence_submission_failure(LaneSubmissionError::Owner(BlengError::Busy {
            reason: BlengBusyReason::Scan,
        }));
    assert_eq!(busy.domain, FailureDomain::Submission);
    assert_eq!(busy.code, "bleng.busy.scan");
}

#[test]
fn invalid_configuration_failure_includes_field_name() {
    let failure = bleng_failure(
        FailureDomain::Lifecycle,
        BlengError::Assembly {
            error: bleng_core::BackendError::InvalidConfiguration {
                field: "timeout_ms".to_owned(),
                detail: "must be positive".to_owned(),
            },
        },
    );
    assert_eq!(failure.code, "bleng.assembly.invalid_configuration");
    assert_eq!(failure.message, "timeout_ms: must be positive");
}
