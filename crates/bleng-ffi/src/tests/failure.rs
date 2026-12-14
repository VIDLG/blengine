use super::*;
use bleng::{BlengBusyReason, BlengContractFailure, BlengNotReadyReason, BlengResource};
use bleng_core::{BleErrorCategory, CommandDispatchError, Platform};

fn details() -> bleng_core::PlatformErrorDetails {
    bleng_core::PlatformErrorDetails {
        platform: Platform::Apple,
        code: Some("42".to_owned()),
        name: Some("SDKError".to_owned()),
        message: Some("SDK é\0message".to_owned()),
        status: Some(42),
        att_code: None,
    }
}

#[test]
fn timeout_validation_enforces_contract_range() {
    assert_eq!(validate_timeout(1), Ok(1));
    assert_eq!(validate_timeout(86_400_000), Ok(86_400_000));
    for invalid in [0, 86_400_001, u32::MAX] {
        let BlengFfiError::Operation { failure } = validate_timeout(invalid).unwrap_err();
        assert_eq!(failure.domain, bleng_core::FailureDomain::Input);
        assert_eq!(failure.code, "invalid_timeout");
    }
}

#[test]
fn every_nested_bleng_reason_retains_a_distinct_stable_code() {
    let domain = bleng_core::FailureDomain::Operation;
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
    cases.push((
        BlengError::ContractFailure {
            reason: BlengContractFailure::InvalidCommandId,
        },
        "contract_failure.invalid_command_id",
    ));
    for (error, suffix) in cases {
        let failure = bleng_failure(domain, error);
        if suffix == "invalid_timeout" {
            assert_eq!(failure.domain, bleng_core::FailureDomain::Input);
            assert_eq!(failure.code, suffix);
        } else {
            assert_eq!(failure.domain, domain);
            assert_eq!(failure.code, format!("bleng.{suffix}"));
        }
        assert!(!failure.message.is_empty());
    }
}

#[test]
fn dispatch_and_backend_categories_preserve_the_original_detail_and_platform_fields() {
    for (error, suffix, message, platform_details) in [
        (
            CommandDispatchError::Closed,
            "closed",
            "backend gate is closed",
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
    ] {
        let failure = bleng_failure(
            bleng_core::FailureDomain::Operation,
            BlengError::DispatchRejected { error },
        );
        assert_eq!(failure.code, format!("bleng.dispatch_rejected.{suffix}"));
        assert_eq!(failure.message, message);
        assert_eq!(failure.platform_details, platform_details);
    }
    for cleanup in [false, true] {
        for (error, suffix, message, platform_details) in [
            (
                bleng_core::BackendError::BackendAssembly {
                    detail: "assembly".to_owned(),
                },
                "backend_assembly",
                "assembly",
                None,
            ),
            (
                bleng_core::BackendError::BackendCleanup {
                    detail: "cleanup".to_owned(),
                    platform_details: Some(Box::new(details())),
                },
                "backend_cleanup",
                "cleanup",
                Some(details()),
            ),
            (
                bleng_core::BackendError::ResourceBusy {
                    detail: "busy".to_owned(),
                },
                "resource_busy",
                "busy",
                None,
            ),
            (
                bleng_core::BackendError::InvalidConfiguration {
                    field: "input".to_owned(),
                    detail: "config".to_owned(),
                },
                "invalid_configuration",
                "input: config",
                None,
            ),
            (
                bleng_core::BackendError::ContractViolation {
                    detail: "contract".to_owned(),
                },
                "contract_violation",
                "contract",
                None,
            ),
        ] {
            let (error, path) = if cleanup {
                (BlengError::Cleanup { error }, "cleanup")
            } else {
                (BlengError::Assembly { error }, "assembly")
            };
            let failure = bleng_failure(bleng_core::FailureDomain::Submission, error);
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
            bleng_core::FailureDomain::Operation,
            BlengError::Operation {
                error: bleng_core::BleEventError {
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
