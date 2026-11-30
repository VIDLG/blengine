//! The FFI error projection is a contract, not a fallback: every actionable supervisor answer keeps
//! its own variant, so a foreign caller never has to parse `Platform { detail }` to learn what to do.

use super::*;

use crate::RecoveryTargetError;
use crate::recovery::RecoveryError;

/// `Platform` is reserved for failures that carry no product-level answer. This list must stay the
/// only route into it; everything else is asserted variant-by-variant below.
fn assert_platform(error: SupervisorError) {
    assert!(
        matches!(
            SupervisorFfiError::from_supervisor(error),
            SupervisorFfiError::Platform { .. }
        ),
        "only an unclassifiable failure may become Platform"
    );
}

#[test]
fn lifecycle_answers_keep_their_own_variants() {
    let cases = [
        (
            SupervisorError::AlreadyActive,
            SupervisorFfiError::AlreadyActive,
        ),
        (
            SupervisorError::AlreadyStarted,
            SupervisorFfiError::AlreadyStarted,
        ),
        (
            SupervisorError::NoActiveSession,
            SupervisorFfiError::NoActiveContext,
        ),
        (
            SupervisorError::PlatformContextMismatch,
            SupervisorFfiError::ContextMismatch,
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(SupervisorFfiError::from_supervisor(error), expected);
    }
}

#[test]
fn recovery_answers_name_the_step_that_answered() {
    assert_eq!(
        SupervisorFfiError::from_supervisor(SupervisorError::RecoveryActionNotPending {
            action: "recreate_central",
        }),
        SupervisorFfiError::RecoveryNotPending {
            action: "recreate_central".to_owned(),
        }
    );
    assert_eq!(
        SupervisorFfiError::from_supervisor(SupervisorError::RecoveryActionNotPlatform {
            action: "retire_old_owner",
        }),
        SupervisorFfiError::RecoveryNotPlatform {
            action: "retire_old_owner".to_owned(),
        }
    );
    assert_eq!(
        SupervisorFfiError::from_supervisor(SupervisorError::RecoveryTargetMissing {
            action: "create_fresh_owner",
        }),
        SupervisorFfiError::RecoveryTargetMissing {
            action: "create_fresh_owner".to_owned(),
        }
    );
    assert_eq!(
        SupervisorFfiError::from_supervisor(SupervisorError::InvalidRecoveryTarget(
            RecoveryTargetError::EmptyScanNamePrefix,
        )),
        SupervisorFfiError::InvalidRecoveryTarget {
            detail: "recovery scan name prefix must not be empty".to_owned(),
        }
    );
    assert_eq!(
        SupervisorFfiError::from_supervisor(SupervisorError::RecoveryActionSequenceMismatch {
            expected: 4,
            received: 3,
        }),
        SupervisorFfiError::RecoverySequenceMismatch {
            expected: 4,
            received: 3,
        }
    );
}

#[test]
fn a_recovery_policy_rejection_reports_a_stable_reason_label() {
    let error = RecoveryError::FreshOwnerReused;
    let expected_reason = error.clone().label();
    assert_eq!(expected_reason, "fresh_owner_reused");
    assert_eq!(
        SupervisorFfiError::from_supervisor(SupervisorError::Recovery(error)),
        SupervisorFfiError::RecoveryRejected {
            reason: expected_reason.to_owned(),
            detail: "fresh owner must differ from the old owner and backend".to_owned(),
        }
    );
}

#[test]
fn cleanup_answers_report_both_legs_and_every_remaining_resource() {
    let mut snapshot = crate::platform::ResourceSnapshot::new();
    snapshot.insert("central".to_owned(), 1);
    snapshot.insert("callbacks".to_owned(), 2);
    assert_eq!(
        SupervisorFfiError::from_supervisor(SupervisorError::NativeResourcesNotZero { snapshot }),
        SupervisorFfiError::ResourcesNotZero {
            resources: vec![
                ForeignResourceCount {
                    name: "callbacks".to_owned(),
                    count: 2,
                },
                ForeignResourceCount {
                    name: "central".to_owned(),
                    count: 1,
                },
            ],
        }
    );
    assert_eq!(
        SupervisorFfiError::from_supervisor(SupervisorError::MissingResource {
            resource: "callbacks".to_owned(),
        }),
        SupervisorFfiError::MissingResource {
            resource: "callbacks".to_owned(),
        }
    );
    assert_eq!(
        SupervisorFfiError::from_supervisor(SupervisorError::StartupCleanup {
            primary_error: "start failed".to_owned(),
            cleanup_error: "dispose failed".to_owned(),
        }),
        SupervisorFfiError::StartupCleanup {
            primary: "start failed".to_owned(),
            cleanup: "dispose failed".to_owned(),
        }
    );
    assert_eq!(
        SupervisorFfiError::from_supervisor(SupervisorError::RetirementCleanup {
            primary_error: "retire failed".to_owned(),
            additional_failures: "reader drain failed".to_owned(),
        }),
        SupervisorFfiError::RetirementCleanup {
            primary: "retire failed".to_owned(),
            additional: "reader drain failed".to_owned(),
        }
    );
}

#[test]
fn configuration_answers_are_input_errors_not_platform_failures() {
    for error in [
        SupervisorError::RequiredResourcesNotConfigured,
        SupervisorError::BlankRequiredResourceName,
        SupervisorError::RecoveryConfiguration(RecoveryError::InvalidOwnerGeneration),
    ] {
        assert!(
            matches!(
                SupervisorFfiError::from_supervisor(error),
                SupervisorFfiError::InvalidConfiguration { .. }
            ),
            "configuration rejected at admission is an input error"
        );
    }
}

#[test]
fn only_opaque_native_and_bleng_failures_fall_into_platform() {
    assert_platform(SupervisorError::Platform {
        detail: "core bluetooth refused the central".to_owned(),
    });
    assert_platform(SupervisorError::Bleng(bleng::BlengError::TransportFault));
}
