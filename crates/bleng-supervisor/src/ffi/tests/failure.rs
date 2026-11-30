use super::*;
use blehub::{BleErrorCategory, CancelOutcome, CommandDispatchError, Platform};
use bleng::{BlengBusyReason, BlengContractFailure, BlengNotReadyReason, BlengResource};

fn details() -> blehub::PlatformErrorDetails {
    blehub::PlatformErrorDetails {
        platform: Platform::Apple,
        code: Some("42".to_owned()),
        name: Some("SDKError".to_owned()),
        message: Some("SDK é\0message".to_owned()),
        status: Some(42),
        att_code: None,
    }
}

#[test]
fn cancellation_answers_are_receipts_and_only_real_faults_are_failures() {
    for outcome in [
        CancelOutcome::Requested,
        CancelOutcome::AlreadyTerminal,
        CancelOutcome::NotInFlight,
        CancelOutcome::NotCancellable,
        CancelOutcome::OwnerUnavailable,
    ] {
        assert_eq!(
            cancel_result_from(Ok(outcome)),
            ForeignCancelResult::Outcome { outcome }
        );
    }
    let cases: [fn() -> BlengError; 3] = [
        || BlengError::Closed,
        || BlengError::TransportFault,
        || BlengError::DispatchRejected {
            error: CommandDispatchError::Closed,
        },
    ];
    for case in cases {
        let expected = bleng_failure(ForeignOperationFailureDomain::Operation, case());
        assert_eq!(
            cancel_result_from(Err(case())),
            ForeignCancelResult::Failed { failure: expected }
        );
    }
}

#[test]
fn every_nested_bleng_reason_retains_a_distinct_stable_code() {
    let domain = ForeignOperationFailureDomain::Operation;
    let mut cases = vec![
        (BlengError::Closed, "closed"),
        (BlengError::Cancelled, "cancelled"),
        (
            BlengError::OperationResultConsumed,
            "operation_result_consumed",
        ),
        (BlengError::Disconnected, "disconnected"),
        (BlengError::InvalidTimeout, "invalid_timeout"),
        (BlengError::Timeout, "timeout"),
        (BlengError::TransportFault, "transport_fault"),
        (BlengError::WorkerStopped, "worker_stopped"),
    ];
    for (reason, suffix) in [
        (
            BlengNotReadyReason::BackendNotAssembled,
            "not_ready.backend_not_assembled",
        ),
        (
            BlengNotReadyReason::NotInitialized,
            "not_ready.not_initialized",
        ),
        (
            BlengNotReadyReason::ScanNotActive,
            "not_ready.scan_not_active",
        ),
        (
            BlengNotReadyReason::ConnectionNotActive,
            "not_ready.connection_not_active",
        ),
        (
            BlengNotReadyReason::GattNotReady,
            "not_ready.gatt_not_ready",
        ),
        (
            BlengNotReadyReason::SubscriptionNotActive,
            "not_ready.subscription_not_active",
        ),
    ] {
        cases.push((BlengError::NotReady { reason }, suffix));
    }
    for (reason, suffix) in [
        (BlengBusyReason::Scan, "busy.scan"),
        (BlengBusyReason::Peripheral, "busy.peripheral"),
        (BlengBusyReason::Gatt, "busy.gatt"),
        (BlengBusyReason::Operation, "busy.operation"),
        (
            BlengBusyReason::BackendSlotOccupied,
            "busy.backend_slot_occupied",
        ),
    ] {
        cases.push((BlengError::Busy { reason }, suffix));
    }
    for (resource, suffix) in [
        (
            BlengResource::PendingWaiters,
            "resource_exhausted.pending_waiters",
        ),
        (
            BlengResource::SubmissionQueue,
            "resource_exhausted.submission_queue",
        ),
        (BlengResource::Identifiers, "resource_exhausted.identifiers"),
    ] {
        cases.push((BlengError::ResourceExhausted { resource }, suffix));
    }
    for (reason, suffix) in [
        (
            BlengContractFailure::InvalidCommandId,
            "contract_failure.invalid_command_id",
        ),
        (
            BlengContractFailure::DuplicateHubOwnership,
            "contract_failure.duplicate_hub_ownership",
        ),
    ] {
        cases.push((BlengError::ContractFailure { reason }, suffix));
    }
    for (error, suffix) in cases {
        let failure = bleng_failure(domain, error);
        if suffix == "invalid_timeout" {
            assert_eq!(failure.domain, ForeignOperationFailureDomain::Input);
            assert_eq!(failure.code, suffix);
        } else {
            assert_eq!(failure.domain, domain);
            assert_eq!(failure.code, format!("bleng.{suffix}"));
        }
        assert!(!failure.message.is_empty());
    }
}

#[test]
fn dispatch_and_hub_categories_preserve_the_original_detail_and_platform_fields() {
    for (error, suffix, message, platform_details) in [
        (
            CommandDispatchError::Closed,
            "closed",
            "BleHub is closed",
            None,
        ),
        (
            CommandDispatchError::InvalidRequest {
                detail: "request".to_owned(),
            },
            "invalid_request",
            "request",
            None,
        ),
        (
            CommandDispatchError::InvalidState {
                detail: "state".to_owned(),
            },
            "invalid_state",
            "state",
            None,
        ),
        (
            CommandDispatchError::ResourceExhausted {
                detail: "resource".to_owned(),
            },
            "resource_exhausted",
            "resource",
            None,
        ),
        (
            CommandDispatchError::BackendUnavailable {
                detail: "SDK detail".to_owned(),
                platform_details: Some(Box::new(details())),
            },
            "backend_unavailable",
            "SDK detail",
            Some(details()),
        ),
        (
            CommandDispatchError::FfiContract {
                detail: "callback".to_owned(),
            },
            "ffi_contract",
            "callback",
            None,
        ),
    ] {
        let failure = bleng_failure(
            ForeignOperationFailureDomain::Operation,
            BlengError::DispatchRejected { error },
        );
        assert_eq!(failure.code, format!("bleng.dispatch_rejected.{suffix}"));
        assert_eq!(failure.message, message);
        assert_eq!(failure.platform_details, platform_details);
    }
    for cleanup in [false, true] {
        for (error, suffix, message, platform_details) in [
            (
                blehub::BleHubError::BackendAssembly {
                    detail: "assembly".to_owned(),
                },
                "backend_assembly",
                "assembly",
                None,
            ),
            (
                blehub::BleHubError::BackendCleanup {
                    detail: "cleanup".to_owned(),
                    platform_details: Some(Box::new(details())),
                },
                "backend_cleanup",
                "cleanup",
                Some(details()),
            ),
            (
                blehub::BleHubError::ResourceBusy {
                    detail: "busy".to_owned(),
                },
                "resource_busy",
                "busy",
                None,
            ),
            (
                blehub::BleHubError::InvalidConfiguration {
                    field: "input".to_owned(),
                    detail: "config".to_owned(),
                },
                "invalid_configuration",
                "config",
                None,
            ),
            (
                blehub::BleHubError::FfiContract {
                    detail: "ffi".to_owned(),
                },
                "ffi_contract",
                "ffi",
                None,
            ),
        ] {
            let (error, path) = if cleanup {
                (BlengError::Cleanup { error }, "cleanup")
            } else {
                (BlengError::Assembly { error }, "assembly")
            };
            let failure = bleng_failure(ForeignOperationFailureDomain::Submission, error);
            assert_eq!(failure.code, format!("bleng.{path}.{suffix}"));
            assert_eq!(failure.message, message);
            assert_eq!(failure.platform_details, platform_details);
        }
    }
}

#[test]
fn every_ble_category_keeps_real_message_and_sdk_details() {
    for (category, suffix) in [
        (BleErrorCategory::Permission, "permission"),
        (BleErrorCategory::AdapterUnavailable, "adapter_unavailable"),
        (BleErrorCategory::InvalidState, "invalid_state"),
        (BleErrorCategory::NotFound, "not_found"),
        (BleErrorCategory::Timeout, "timeout"),
        (BleErrorCategory::Cancelled, "cancelled"),
        (BleErrorCategory::OperationAborted, "operation_aborted"),
        (BleErrorCategory::Connection, "connection"),
        (BleErrorCategory::Gatt, "gatt"),
        (BleErrorCategory::Protocol, "protocol"),
        (BleErrorCategory::NotSupported, "not_supported"),
        (BleErrorCategory::Backend, "backend"),
        (BleErrorCategory::Internal, "internal"),
    ] {
        let failure = bleng_failure(
            ForeignOperationFailureDomain::Operation,
            BlengError::Operation {
                error: blehub::BleEventError {
                    category,
                    message: "real BLE é\0".to_owned(),
                    platform_details: Some(Box::new(details())),
                },
            },
        );
        assert_eq!(failure.code, format!("bleng.operation.{suffix}"));
        assert_eq!(failure.message, "real BLE é\0");
        assert_eq!(failure.platform_details, Some(details()));
    }
}
