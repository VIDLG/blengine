//! One failure projection for every surface: which boundary answered, a stable code, and the
//! platform's own details.
//!
//! This module is FFI-free on purpose. The same table answers three callers that must not drift:
//!
//! - the UniFFI views (`crate::ffi`), which hand `ForeignOperationFailure` to the React Native
//!   bridge;
//! - a Rust host (`bleng-host`), whose `HostError` covers *more* error types than any single FFI
//!   view (assembly, recovery, every submission and every lane);
//! - a product adapter that composes through `bleng-host` (the Tauri plugin), which serializes the
//!   projection as `{ domain, code, message, platform? }`.
//!
//! `code` is the only field safe for control flow. `message` is raw display text from the layer
//! that failed, and `platform_details` carries the numeric status / ATT code when the platform
//! reported one.
//!
//! The table is deliberately *exhaustive*: every variant of every error that can reach a caller has
//! a row, so adding an error variant fails the build here instead of silently becoming
//! `internal_error` at some adapter boundary.

use blehub::{
    BleErrorCategory, BleEventError, BleHubError, CommandDispatchError, PlatformErrorDetails,
};
use bleng::{
    BlengBusyReason, BlengContractFailure, BlengError, BlengNotReadyReason, BlengResource,
};

use crate::{
    AdapterSubmissionError, BondProgressError, BondSubmissionError, CompanionPresenceDeliveryError,
    CompanionPresenceSubmissionError, ConnectionSubmissionError, NotificationDeliveryError,
    NotificationSubmissionError, ScanDeliveryError, ScanSubmissionError, SupervisorOperationError,
};

/// Where in the operation path a failure was observed.
///
/// A projection, not a new runtime taxonomy: every variant maps from an existing Rust error. The
/// six names are the vocabulary every surface uses (`input`, `submission`, `operation`,
/// `observation`, `delivery`, `lifecycle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureDomain {
    Input,
    Submission,
    Operation,
    Observation,
    Delivery,
    Lifecycle,
}

impl std::fmt::Display for FailureDomain {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Input => "input",
            Self::Submission => "submission",
            Self::Operation => "operation",
            Self::Observation => "observation",
            Self::Delivery => "delivery",
            Self::Lifecycle => "lifecycle",
        })
    }
}

/// Identity-free product failure: the one shape a caller branches on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationFailure {
    pub domain: FailureDomain,
    /// Stable and dotted (`bleng.timeout`, `delivery.pull_busy`, …). Branch on this.
    pub code: String,
    /// Raw display text. Wording may change; never use it for control flow.
    pub message: String,
    /// What the platform itself reported, when it reported anything.
    pub platform_details: Option<PlatformErrorDetails>,
}

impl OperationFailure {
    pub fn new(domain: FailureDomain, code: &str, message: &str) -> Self {
        Self {
            domain,
            code: code.to_owned(),
            message: message.to_owned(),
            platform_details: None,
        }
    }

    pub fn input(code: &str, message: &str) -> Self {
        Self::new(FailureDomain::Input, code, message)
    }
}

impl std::fmt::Display for OperationFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}/{}: {}", self.domain, self.code, self.message)
    }
}

impl std::error::Error for OperationFailure {}

/// Maps one BLeng failure onto the projection, in the domain of the boundary that observed it.
pub fn bleng_failure(domain: FailureDomain, error: BlengError) -> OperationFailure {
    let (code, message) = match error {
        BlengError::Closed => ("closed", "BLeng is closed".to_owned()),
        BlengError::Cancelled => ("cancelled", "BLeng operation was cancelled".to_owned()),
        BlengError::OperationResultConsumed => (
            "operation_result_consumed",
            "BLeng operation result was already consumed".to_owned(),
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
            BlengContractFailure::DuplicateHubOwnership => (
                "contract_failure.duplicate_hub_ownership",
                "duplicate Hub ownership".to_owned(),
            ),
        },
        BlengError::DispatchRejected { error } => return dispatch_failure(domain, error),
        BlengError::Operation { error } => return ble_failure(domain, "bleng.operation", error),
        BlengError::Assembly { error } => return hub_failure(domain, "bleng.assembly", error),
        BlengError::Cleanup { error } => return hub_failure(domain, "bleng.cleanup", error),
        BlengError::Timeout => ("timeout", "BLeng operation timed out".to_owned()),
        BlengError::TransportFault => ("transport_fault", "BLeng transport fault".to_owned()),
        BlengError::WorkerStopped => ("worker_stopped", "BLeng worker stopped".to_owned()),
    };
    OperationFailure::new(domain, &format!("bleng.{code}"), &message)
}

/// A backend or engine refusal, in the domain of the request that asked for it.
fn dispatch_failure(domain: FailureDomain, error: CommandDispatchError) -> OperationFailure {
    let mut platform_details = None;
    let (code, message) = match error {
        CommandDispatchError::Closed => ("closed", "BleHub is closed".to_owned()),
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
        CommandDispatchError::FfiContract { detail } => ("ffi_contract", detail),
    };
    OperationFailure {
        domain,
        code: format!("bleng.dispatch_rejected.{code}"),
        message,
        platform_details: platform_details.map(|details| *details),
    }
}

/// An engine-level (assembly, cleanup, configuration) failure.
fn hub_failure(domain: FailureDomain, path: &str, error: BleHubError) -> OperationFailure {
    let mut platform_details = None;
    let (code, message) = match error {
        BleHubError::BackendAssembly { detail } => ("backend_assembly", detail),
        BleHubError::BackendCleanup {
            detail,
            platform_details: details,
        } => {
            platform_details = details;
            ("backend_cleanup", detail)
        }
        BleHubError::ResourceBusy { detail } => ("resource_busy", detail),
        BleHubError::InvalidConfiguration { detail, .. } => ("invalid_configuration", detail),
        BleHubError::FfiContract { detail } => ("ffi_contract", detail),
    };
    OperationFailure {
        domain,
        code: format!("{path}.{code}"),
        message,
        platform_details: platform_details.map(|details| *details),
    }
}

/// A BLE operation terminal, coded by the contract's own error category.
pub(crate) fn ble_failure(
    domain: FailureDomain,
    path: &str,
    error: BleEventError,
) -> OperationFailure {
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
    OperationFailure {
        domain,
        code: format!("{path}.{category}"),
        message: error.message,
        platform_details: error.platform_details.map(|details| *details),
    }
}

impl From<SupervisorOperationError> for OperationFailure {
    fn from(error: SupervisorOperationError) -> Self {
        let (code, message) = match error {
            SupervisorOperationError::NoActiveSession => (
                "supervisor.no_active_session",
                "supervisor has no active session",
            ),
            SupervisorOperationError::StaleContext => (
                "supervisor.stale_context",
                "operation context does not match the active owner",
            ),
            SupervisorOperationError::RecoveryNotReady => (
                "supervisor.recovery_not_ready",
                "supervisor recovery is not ready for operations",
            ),
            SupervisorOperationError::SupervisorBusy => (
                "supervisor.busy",
                "supervisor operation is already in progress",
            ),
            SupervisorOperationError::SupervisorUnavailable => {
                ("supervisor.unavailable", "supervisor is unavailable")
            }
            SupervisorOperationError::InvalidContext { detail } => {
                return Self::input("supervisor.invalid_context", &detail);
            }
            SupervisorOperationError::Bleng { error } => {
                return bleng_failure(FailureDomain::Submission, error);
            }
        };
        Self::new(FailureDomain::Lifecycle, code, message)
    }
}

/// One submission was refused before anything reached the platform.
///
/// The owner arm keeps the inner classification, so a caller sees the engine's own reason rather
/// than "submission failed"; the two bookkeeping arms say which lane could not be installed. Each
/// code below is the one the React Native bridge already reports for the same refusal.
impl From<AdapterSubmissionError> for OperationFailure {
    fn from(error: AdapterSubmissionError) -> Self {
        match error {
            AdapterSubmissionError::Owner(error) => Self::new(
                FailureDomain::Submission,
                "adapter.observation_rejected",
                &error.to_string(),
            ),
            AdapterSubmissionError::OwnerRetired => Self::new(
                FailureDomain::Lifecycle,
                "adapter.owner_retired",
                "adapter source owner retired",
            ),
            AdapterSubmissionError::Unavailable => Self::new(
                FailureDomain::Submission,
                "adapter.observation_unavailable",
                "adapter observation synchronization failed",
            ),
        }
    }
}

impl From<ConnectionSubmissionError> for OperationFailure {
    fn from(error: ConnectionSubmissionError) -> Self {
        match error {
            ConnectionSubmissionError::Owner { error } => error.into(),
            ConnectionSubmissionError::OwnerRetired => Self::new(
                FailureDomain::Lifecycle,
                "delivery.owner_retired",
                "connection source owner retired",
            ),
            ConnectionSubmissionError::Unavailable => Self::new(
                FailureDomain::Delivery,
                "delivery.unavailable",
                "connection lane synchronization failed",
            ),
        }
    }
}

impl From<NotificationSubmissionError> for OperationFailure {
    fn from(error: NotificationSubmissionError) -> Self {
        match error {
            NotificationSubmissionError::Owner { error } => error.into(),
            NotificationSubmissionError::OwnerRetired => Self::new(
                FailureDomain::Lifecycle,
                "delivery.owner_retired",
                "notification source owner retired",
            ),
            NotificationSubmissionError::Unavailable => Self::new(
                FailureDomain::Delivery,
                "delivery.unavailable",
                "notification delivery synchronization failed",
            ),
        }
    }
}

impl From<BondSubmissionError> for OperationFailure {
    fn from(error: BondSubmissionError) -> Self {
        match error {
            BondSubmissionError::Owner { error } => error.into(),
            BondSubmissionError::OwnerRetired => Self::new(
                FailureDomain::Lifecycle,
                "delivery.owner_retired",
                "bond source owner retired",
            ),
            BondSubmissionError::Unavailable => Self::new(
                FailureDomain::Delivery,
                "delivery.unavailable",
                "bond progress lane synchronization failed",
            ),
        }
    }
}

impl From<CompanionPresenceSubmissionError> for OperationFailure {
    fn from(error: CompanionPresenceSubmissionError) -> Self {
        match error {
            CompanionPresenceSubmissionError::Owner(error) => Self::new(
                FailureDomain::Submission,
                "companion.presence_observation_rejected",
                &error.to_string(),
            ),
            CompanionPresenceSubmissionError::OwnerRetired => Self::new(
                FailureDomain::Lifecycle,
                "companion.presence_owner_retired",
                "companion presence source owner retired",
            ),
            CompanionPresenceSubmissionError::Unavailable => Self::new(
                FailureDomain::Submission,
                "companion.presence_observation_unavailable",
                "companion presence observation synchronization failed",
            ),
        }
    }
}

impl From<ScanSubmissionError> for OperationFailure {
    fn from(error: ScanSubmissionError) -> Self {
        match error {
            ScanSubmissionError::Owner(error) => error.into(),
            ScanSubmissionError::DeliveryBusy => Self::new(
                FailureDomain::Delivery,
                "delivery.busy",
                "another scan delivery is still attached",
            ),
            ScanSubmissionError::OwnerRetired => Self::new(
                FailureDomain::Lifecycle,
                "delivery.owner_retired",
                "scan source owner retired",
            ),
            ScanSubmissionError::Unavailable => Self::new(
                FailureDomain::Delivery,
                "delivery.unavailable",
                "scan delivery synchronization failed",
            ),
        }
    }
}

/// One observation lane's terminal.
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

/// A subscription value lane's terminal.
pub fn notification_delivery_failure(error: NotificationDeliveryError) -> OperationFailure {
    let (code, message) = match error {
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

/// A companion-presence lane's terminal.
pub fn companion_presence_delivery_failure(
    error: CompanionPresenceDeliveryError,
) -> OperationFailure {
    let (code, message) = match error {
        CompanionPresenceDeliveryError::PullBusy => (
            "delivery.pull_busy",
            "another companion-presence pull is pending",
        ),
        CompanionPresenceDeliveryError::Overflow => {
            ("delivery.overflow", "companion presence budget exhausted")
        }
        CompanionPresenceDeliveryError::OwnerRetired => (
            "delivery.owner_retired",
            "companion presence source owner retired",
        ),
        CompanionPresenceDeliveryError::Detached => {
            ("delivery.detached", "companion presence endpoint detached")
        }
        CompanionPresenceDeliveryError::Unavailable => (
            "delivery.unavailable",
            "companion presence synchronization failed",
        ),
    };
    OperationFailure::new(FailureDomain::Delivery, code, message)
}

/// A bond progress lane's terminal.
pub fn bond_progress_failure(error: BondProgressError) -> OperationFailure {
    match error {
        BondProgressError::Pending => OperationFailure::new(
            FailureDomain::Delivery,
            "delivery.pull_busy",
            "another bond-progress pull is pending",
        ),
        BondProgressError::Unavailable => OperationFailure::new(
            FailureDomain::Delivery,
            "delivery.unavailable",
            "bond progress bookkeeping is unavailable",
        ),
    }
}

#[cfg(test)]
#[path = "failure_tests.rs"]
mod tests;
