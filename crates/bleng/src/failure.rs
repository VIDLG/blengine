//! One failure projection for every surface: which boundary answered, a stable code, and the
//! platform's own details.
//!
//! `code` is the only field safe for control flow. `message` is raw display text from the layer
//! that failed, and `platform_details` carries the numeric status / ATT code when the platform
//! reported one.

use bleng_core::{BackendError, BleErrorCategory, BleEventError, CommandDispatchError};
pub use bleng_core::{FailureDomain, OperationFailure};

use crate::{
    BlengBusyReason, BlengContractFailure, BlengError, BlengNotReadyReason, BlengResource,
    ProviderError,
    lanes::{
        BondProgressEnd, LaneSubmissionError, NotificationDeliveryError, RetainedLaneError,
        ScanDeliveryError, StreamDeliveryError,
    },
};

impl From<ProviderError> for OperationFailure {
    fn from(error: ProviderError) -> Self {
        match error {
            ProviderError::NotLinked(_) => {
                Self::new(FailureDomain::Lifecycle, "provider", error.to_string())
            }
            ProviderError::Apple(backend_error) | ProviderError::Android(backend_error) => {
                gate_failure(FailureDomain::Lifecycle, "provider", backend_error)
            }
        }
    }
}

impl From<BlengError> for OperationFailure {
    fn from(error: BlengError) -> Self {
        bleng_failure(FailureDomain::Operation, error)
    }
}

impl From<ScanDeliveryError> for OperationFailure {
    fn from(error: ScanDeliveryError) -> Self {
        scan_delivery_failure(error)
    }
}

impl From<NotificationDeliveryError> for OperationFailure {
    fn from(error: NotificationDeliveryError) -> Self {
        notification_delivery_failure(error)
    }
}

/// Maps one Bleng failure onto the projection, in the domain of the boundary that observed it.
pub fn bleng_failure(domain: FailureDomain, error: BlengError) -> OperationFailure {
    let (code, message) = match error {
        BlengError::Closed => ("closed", "Bleng is closed".to_owned()),
        BlengError::Cancelled => ("cancelled", "Bleng operation was cancelled".to_owned()),
        BlengError::OperationResultConsumed => (
            "operation_result_consumed",
            "Bleng operation result was already consumed".to_owned(),
        ),
        BlengError::Disconnected => ("disconnected", "BLE connection was lost".to_owned()),
        BlengError::InvalidTimeout => {
            return OperationFailure::input(
                "invalid_timeout",
                "timeout must be between 1 ms and 24 hours",
            );
        }
        BlengError::NotReady { reason } => match reason {
            BlengNotReadyReason::BackendNotAssembled => (
                "not_ready.backend_not_assembled",
                "no backend has been assembled".to_owned(),
            ),
            BlengNotReadyReason::NotInitialized => (
                "not_ready.not_initialized",
                "adapter initialization has not completed".to_owned(),
            ),
            BlengNotReadyReason::ScanNotActive => {
                ("not_ready.scan_not_active", "scan is not active".to_owned())
            }
            BlengNotReadyReason::ConnectionNotActive => (
                "not_ready.connection_not_active",
                "connection is not active".to_owned(),
            ),
            BlengNotReadyReason::GattNotReady => {
                ("not_ready.gatt_not_ready", "GATT is not ready".to_owned())
            }
            BlengNotReadyReason::SubscriptionNotActive => (
                "not_ready.subscription_not_active",
                "subscription is not active".to_owned(),
            ),
        },
        BlengError::Busy { reason } => match reason {
            BlengBusyReason::Scan => ("busy.scan", "scan is busy".to_owned()),
            BlengBusyReason::Peripheral => ("busy.peripheral", "peripheral is busy".to_owned()),
            BlengBusyReason::Gatt => ("busy.gatt", "GATT is busy".to_owned()),
            BlengBusyReason::Operation => (
                "busy.operation",
                "a conflicting operation is pending".to_owned(),
            ),
            BlengBusyReason::BackendSlotOccupied => (
                "busy.backend_slot_occupied",
                "backend slot is occupied".to_owned(),
            ),
        },
        BlengError::ResourceExhausted { resource } => match resource {
            BlengResource::PendingWaiters => (
                "resource_exhausted.pending_waiters",
                "pending waiter capacity exhausted".to_owned(),
            ),
            BlengResource::SubmissionQueue => (
                "resource_exhausted.submission_queue",
                "submission queue capacity exhausted".to_owned(),
            ),
            BlengResource::Identifiers => (
                "resource_exhausted.identifiers",
                "identifier capacity exhausted".to_owned(),
            ),
        },
        BlengError::ContractFailure { reason } => match reason {
            BlengContractFailure::InvalidCommandId => (
                "contract_failure.invalid_command_id",
                "invalid command identity".to_owned(),
            ),
        },
        BlengError::DispatchRejected { error } => return dispatch_failure(domain, error),
        BlengError::Operation { error } => return ble_failure(domain, "bleng.operation", error),
        BlengError::Assembly { error } => return gate_failure(domain, "bleng.assembly", error),
        BlengError::Cleanup { error } => return gate_failure(domain, "bleng.cleanup", error),
        BlengError::Timeout => ("timeout", "Bleng operation timed out".to_owned()),
        BlengError::TransportFault => ("transport_fault", "Bleng transport fault".to_owned()),
        BlengError::WorkerStopped | BlengError::RollbackWorkerStopped { .. } => {
            ("worker_stopped", error.to_string())
        }
    };
    OperationFailure::new(domain, &format!("bleng.{code}"), &message)
}

fn dispatch_failure(domain: FailureDomain, error: CommandDispatchError) -> OperationFailure {
    let mut platform_details = None;
    let (code, message) = match error {
        CommandDispatchError::Closed => ("closed", "backend gate is closed".to_owned()),
        CommandDispatchError::InvalidRequest { detail } => ("invalid_request", detail),
        CommandDispatchError::InvalidState { detail } => ("invalid_state", detail),
        CommandDispatchError::ResourceExhausted { detail } => ("resource_exhausted", detail),
        CommandDispatchError::BackendUnavailable {
            detail,
            platform_details: details,
        } => {
            platform_details = details;
            ("backend_unavailable", detail)
        }
        CommandDispatchError::NotSupported { detail } => ("not_supported", detail),
    };
    OperationFailure::new(domain, &format!("bleng.dispatch_rejected.{code}"), message)
        .with_platform(platform_details)
}

fn gate_failure(domain: FailureDomain, path: &str, error: BackendError) -> OperationFailure {
    let mut platform_details = None;
    let (code, message) = match error {
        BackendError::BackendAssembly { detail } => ("backend_assembly", detail),
        BackendError::BackendCleanup {
            detail,
            platform_details: details,
        } => {
            platform_details = details;
            ("backend_cleanup", detail)
        }
        BackendError::ResourceBusy { detail } => ("resource_busy", detail),
        BackendError::InvalidConfiguration { field, detail } => {
            ("invalid_configuration", format!("{field}: {detail}"))
        }
        BackendError::ContractViolation { detail } => ("contract_violation", detail),
    };
    OperationFailure::new(domain, &format!("{path}.{code}"), message)
        .with_platform(platform_details)
}

/// A BLE operation terminal, coded by the contract's own error category.
pub fn ble_failure(domain: FailureDomain, path: &str, error: BleEventError) -> OperationFailure {
    let category = match error.category {
        BleErrorCategory::Permission => "permission",
        BleErrorCategory::AdapterUnavailable => "adapter_unavailable",
        BleErrorCategory::InvalidState => "invalid_state",
        BleErrorCategory::NotFound => "not_found",
        BleErrorCategory::Timeout => "timeout",
        BleErrorCategory::Cancelled => "cancelled",
        BleErrorCategory::OperationAborted => "operation_aborted",
        BleErrorCategory::Connection => "connection",
        BleErrorCategory::Gatt => "gatt",
        BleErrorCategory::Protocol => "protocol",
        BleErrorCategory::NotSupported => "not_supported",
        BleErrorCategory::Backend => "backend",
        BleErrorCategory::Internal => "internal",
    };
    OperationFailure::new(domain, &format!("{path}.{category}"), error.message)
        .with_platform(error.platform_details)
}

fn scoped_submission_failure(
    retired_code: &str,
    retired_msg: &str,
    unavailable_code: &str,
    unavailable_msg: &str,
    error: LaneSubmissionError,
) -> OperationFailure {
    match error {
        LaneSubmissionError::Owner(error) => bleng_failure(FailureDomain::Submission, error),
        LaneSubmissionError::DeliveryBusy => OperationFailure::new(
            FailureDomain::Delivery,
            "delivery.busy",
            "another delivery is still attached",
        ),
        LaneSubmissionError::OwnerRetired => {
            OperationFailure::new(FailureDomain::Lifecycle, retired_code, retired_msg)
        }
        LaneSubmissionError::Unavailable => {
            OperationFailure::new(FailureDomain::Submission, unavailable_code, unavailable_msg)
        }
    }
}

pub fn adapter_submission_failure(error: LaneSubmissionError) -> OperationFailure {
    scoped_submission_failure(
        "adapter.owner_retired",
        "adapter source owner retired",
        "adapter.observation_unavailable",
        "adapter observation synchronization failed",
        error,
    )
}

pub fn companion_presence_submission_failure(error: LaneSubmissionError) -> OperationFailure {
    scoped_submission_failure(
        "companion.presence_owner_retired",
        "companion presence source owner retired",
        "companion.presence_observation_unavailable",
        "companion presence observation synchronization failed",
        error,
    )
}

impl From<LaneSubmissionError> for OperationFailure {
    fn from(error: LaneSubmissionError) -> Self {
        match error {
            LaneSubmissionError::Owner(error) => bleng_failure(FailureDomain::Submission, error),
            LaneSubmissionError::DeliveryBusy => Self::new(
                FailureDomain::Delivery,
                "delivery.busy",
                "another observation delivery is still attached",
            ),
            LaneSubmissionError::OwnerRetired => Self::new(
                FailureDomain::Lifecycle,
                "delivery.owner_retired",
                "observation source owner retired",
            ),
            LaneSubmissionError::Unavailable => Self::new(
                FailureDomain::Delivery,
                "delivery.unavailable",
                "observation lane synchronization failed",
            ),
        }
    }
}

pub fn scan_delivery_failure(error: ScanDeliveryError) -> OperationFailure {
    let (code, message) = match error {
        ScanDeliveryError::PullBusy => ("delivery.pull_busy", "another scan pull is pending"),
        ScanDeliveryError::StartFailed => (
            "delivery.start_failed",
            "scan start failed; observation detached without native rollback",
        ),
        ScanDeliveryError::AdvertisementOverflow => (
            "delivery.advertisement_overflow",
            "scan advertisement count budget exhausted",
        ),
        ScanDeliveryError::ByteOverflow => (
            "delivery.byte_overflow",
            "scan advertisement data budget exhausted",
        ),
        ScanDeliveryError::StopDataOverflow => (
            "delivery.stop_data_overflow",
            "scan stop error data budget exhausted",
        ),
        ScanDeliveryError::PendingEventOverflow => (
            "delivery.pending_event_overflow",
            "scan end-before-start staging budget exhausted",
        ),
        ScanDeliveryError::OwnerRetired => ("delivery.owner_retired", "scan source owner retired"),
        ScanDeliveryError::Detached => ("delivery.detached", "scan observation endpoint detached"),
        ScanDeliveryError::Unavailable => (
            "delivery.unavailable",
            "scan delivery synchronization failed",
        ),
        ScanDeliveryError::ConflictingStart => (
            "delivery.conflicting_start",
            "scan start identity conflicts with its earlier binding",
        ),
    };
    OperationFailure::new(FailureDomain::Delivery, code, message)
}

pub fn notification_delivery_failure(error: NotificationDeliveryError) -> OperationFailure {
    let (code, message) = match error {
        NotificationDeliveryError::PullBusy => {
            ("delivery.pull_busy", "another notification pull is pending")
        }
        NotificationDeliveryError::StartFailed => (
            "delivery.start_failed",
            "notification subscription enable failed; observation detached without native rollback",
        ),
        NotificationDeliveryError::ValueOverflow => (
            "delivery.value_overflow",
            "notification value backlog exhausted",
        ),
        NotificationDeliveryError::ByteOverflow => (
            "delivery.byte_overflow",
            "notification value byte budget exhausted",
        ),
        NotificationDeliveryError::OwnerRetired => (
            "delivery.owner_retired",
            "notification source owner retired",
        ),
        NotificationDeliveryError::Detached => (
            "delivery.detached",
            "notification observation endpoint detached",
        ),
        NotificationDeliveryError::Unavailable => (
            "delivery.unavailable",
            "notification delivery synchronization failed",
        ),
        NotificationDeliveryError::ConflictingSource => (
            "delivery.conflicting_source",
            "notification state change named another attribute",
        ),
    };
    OperationFailure::new(FailureDomain::Delivery, code, message)
}

pub fn stream_delivery_failure(
    label: &str,
    overflow_code: &str,
    error: StreamDeliveryError,
) -> OperationFailure {
    let (code, message) = match error {
        StreamDeliveryError::PullBusy => (
            "delivery.pull_busy",
            format!("another {label} pull is pending"),
        ),
        StreamDeliveryError::Overflow => (overflow_code, format!("{label} budget exhausted")),
        StreamDeliveryError::OwnerRetired => (
            "delivery.owner_retired",
            format!("{label} source owner retired"),
        ),
        StreamDeliveryError::Detached => {
            ("delivery.detached", format!("{label} endpoint detached"))
        }
        StreamDeliveryError::Unavailable => (
            "delivery.unavailable",
            format!("{label} synchronization failed"),
        ),
    };
    OperationFailure::new(FailureDomain::Delivery, code, message)
}

pub fn adapter_delivery_failure(error: StreamDeliveryError) -> OperationFailure {
    stream_delivery_failure("adapter observation", "delivery.snapshot_overflow", error)
}

pub fn companion_presence_delivery_failure(error: StreamDeliveryError) -> OperationFailure {
    stream_delivery_failure("companion presence", "delivery.presence_overflow", error)
}

fn retained_lane_failure(
    busy_msg: &'static str,
    unavailable_msg: &'static str,
    error: RetainedLaneError,
) -> OperationFailure {
    match error {
        RetainedLaneError::Pending => {
            OperationFailure::new(FailureDomain::Delivery, "delivery.pull_busy", busy_msg)
        }
        RetainedLaneError::Unavailable => OperationFailure::new(
            FailureDomain::Delivery,
            "delivery.unavailable",
            unavailable_msg,
        ),
    }
}

pub fn connection_lane_failure(error: RetainedLaneError) -> OperationFailure {
    retained_lane_failure(
        "another connection-end pull is pending",
        "connection lane bookkeeping is unavailable",
        error,
    )
}

pub fn bond_progress_failure(error: RetainedLaneError) -> OperationFailure {
    retained_lane_failure(
        "another bond-progress pull is pending",
        "bond progress bookkeeping is unavailable",
        error,
    )
}

pub fn bond_progress_end_failure(end: BondProgressEnd) -> Option<OperationFailure> {
    match end {
        BondProgressEnd::Terminal => None,
        BondProgressEnd::StartFailed => Some(OperationFailure::new(
            FailureDomain::Delivery,
            "delivery.start_failed",
            "bond command failed before progress could start; inspect wait_result for the cause",
        )),
        BondProgressEnd::Overflow => Some(OperationFailure::new(
            FailureDomain::Delivery,
            "bond_progress.overflow",
            "bond progress buffer overflowed and ended the lane",
        )),
        BondProgressEnd::OwnerRetired => Some(OperationFailure::new(
            FailureDomain::Lifecycle,
            "bond_progress.owner_retired",
            "the source owner retired before the bond ended",
        )),
        BondProgressEnd::ConnectionLost => Some(OperationFailure::new(
            FailureDomain::Operation,
            "bond_progress.connection_lost",
            "the link ended before the bond reached a terminal state",
        )),
    }
}

#[cfg(test)]
#[path = "tests/failure_tests.rs"]
mod tests;
