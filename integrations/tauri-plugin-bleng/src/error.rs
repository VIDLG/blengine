//! One serialized failure type for every command.
//!
//! The *projection* is not defined here: `bleng_host::OperationFailure` (which the supervisor's
//! shared table builds) decides the domain, the code and the platform details, so a Tauri window,
//! the UniFFI views and the React Native bridge cannot disagree about what a failure is called.
//! This module only renders that projection for the IPC boundary, adds the failures a *window* can
//! produce on its own (an unknown operation id, a second scan, an idle pull), and serializes it.
//!
//! Transport differs on purpose: RN resolves with a `{ failure }` arm, a Tauri command rejects, and
//! the rejection payload *is* the failure object. The fields are the same.

use bleng_host::{
    BondProgressError, CompanionPresenceDeliveryError, FailureDomain, HostError,
    NotificationDeliveryError, OperationFailure, bond_progress_failure,
    companion_presence_delivery_failure, notification_delivery_failure,
};
use bleng_protocol::PlatformDetailsDto;
use serde::ser::{Serialize, SerializeStruct, Serializer};

/// One command failure.
///
/// `domain` names the boundary, `code` is the only field safe for control flow, and `message` is raw
/// display text. `platform` carries the platform's numeric status / ATT code when it reported one.
#[derive(Clone, Debug)]
pub struct Failure {
    pub domain: FailureDomain,
    pub code: String,
    pub message: String,
    pub platform: Option<Box<PlatformDetailsDto>>,
}

impl Failure {
    fn new(domain: FailureDomain, code: &str, message: impl Into<String>) -> Self {
        Self {
            domain,
            code: code.to_owned(),
            message: message.into(),
            platform: None,
        }
    }

    /// The caller passed something unusable. `code` names the field's problem.
    pub(crate) fn input(code: &str, message: impl Into<String>) -> Self {
        Self::new(FailureDomain::Input, code, message)
    }

    pub(crate) fn operation(code: &str, message: impl Into<String>) -> Self {
        Self::new(FailureDomain::Operation, code, message)
    }

    pub(crate) fn lifecycle(code: &str, message: impl Into<String>) -> Self {
        Self::new(FailureDomain::Lifecycle, code, message)
    }

    /// A host error, projected by the one shared table.
    pub(crate) fn host(error: HostError) -> Self {
        OperationFailure::from(error).into()
    }

    /// A failed operation terminal, named by the operation's own wire name.
    ///
    /// `domain`/`code` come from the host, so `bleng.timeout` is the same word here as on the React
    /// Native surface; the name is prefixed to the message so a window still learns *which* request
    /// failed. The name is the shared [`OperationKindDto`], not a second per-callsite string.
    pub(crate) fn terminal(kind: bleng_protocol::OperationKindDto, error: HostError) -> Self {
        let mut failure = Self::host(error);
        failure.message = format!("{kind}: {}", failure.message);
        failure
    }

    /// A projection could not be serialized. A host defect, never a BLE fact: the operation's
    /// terminal was reached, so this must not be reported as an operation failure.
    pub(crate) fn encode_failed(
        kind: bleng_protocol::OperationKindDto,
        error: impl std::fmt::Display,
    ) -> Self {
        Self::operation("encode_failed", format!("{kind}: {error}"))
    }

    pub(crate) fn unknown_operation(operation: u64) -> Self {
        Self::operation(
            "unknown_operation",
            format!("operation {operation} is not pending in this window"),
        )
    }

    /// A `wait_*`/`bond_next` asked of a submission of the wrong kind. The message names what the
    /// submission actually is, so a caller learns which `wait_*` it should have used.
    pub(crate) fn wrong_operation(
        operation: u64,
        kind: bleng_protocol::OperationKindDto,
        expected: &str,
    ) -> Self {
        Self::operation(
            "wrong_operation",
            format!("operation {operation} is a {kind} submission, not {expected}"),
        )
    }

    /// Not a link this window can still hear about: neither live nor ended-but-retained.
    pub(crate) fn unknown_connection(connection: u64) -> Self {
        Self::operation(
            "unknown_connection",
            format!("connection {connection} is not known in this window"),
        )
    }

    pub(crate) fn no_scan() -> Self {
        Self::operation("no_scan", "no scan lane is open in this window")
    }

    pub(crate) fn scan_active() -> Self {
        Self::new(
            FailureDomain::Submission,
            "scan_active",
            "a scan lane is already open in this window; stop it first",
        )
    }

    pub(crate) fn no_subscription(subscription: u64) -> Self {
        Self::operation(
            "no_subscription",
            format!("subscription {subscription} is not open in this window"),
        )
    }

    pub(crate) fn no_companion_presence() -> Self {
        Self::operation(
            "no_companion_presence",
            "no companion-presence lane is open in this window",
        )
    }

    /// A pull that stayed outstanding past the caller's own budget. The lane is untouched:
    /// dropping a pull is cancel-safe, and the next one sees whatever arrived meanwhile.
    pub(crate) fn lane_timeout(lane: &str, budget_ms: u64) -> Self {
        Self::operation(
            "bleng.timeout",
            format!("no {lane} lane item within {budget_ms} ms"),
        )
    }

    /// A subscription lane that failed. Overflow is fail-closed by design: the lane ends instead
    /// of dropping values, and the consumer is told which budget it exceeded.
    pub(crate) fn notification_delivery(error: NotificationDeliveryError) -> Self {
        notification_delivery_failure(error).into()
    }

    pub(crate) fn companion_presence_delivery(error: CompanionPresenceDeliveryError) -> Self {
        companion_presence_delivery_failure(error).into()
    }

    pub(crate) fn bond_delivery(error: BondProgressError) -> Self {
        bond_progress_failure(error).into()
    }

    pub(crate) fn shutting_down() -> Self {
        Self::lifecycle("bleng.closed", "the BLE owner has been shut down")
    }
}

impl From<OperationFailure> for Failure {
    fn from(failure: OperationFailure) -> Self {
        Self {
            domain: failure.domain,
            code: failure.code,
            message: failure.message,
            // `PlatformErrorDetails` is the contract's shape; the wire mirror is the protocol's.
            // Boxed for the same reason the contract boxes it: three options strings and two
            // numeric codes would push every `Result` past the error-size budget.
            platform: failure
                .platform_details
                .as_ref()
                .map(|details| Box::new(PlatformDetailsDto::from(details))),
        }
    }
}

/// Serialized by hand because `FailureDomain` is the *shared* enum (so it is not a second one), and
/// the domain's JSON spelling is this crate's business: `serde` is not a dependency of the core
/// crates, and it should not become one for a label.
impl Serialize for Failure {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut record = serializer.serialize_struct("Failure", 4)?;
        record.serialize_field("domain", self.domain.to_string().as_str())?;
        record.serialize_field("code", &self.code)?;
        record.serialize_field("message", &self.message)?;
        match &self.platform {
            Some(platform) => record.serialize_field("platform", platform)?,
            None => record.skip_field("platform")?,
        }
        record.end()
    }
}

/// Every command's result type.
pub(crate) type CommandResult<T> = std::result::Result<T, Failure>;

impl std::fmt::Display for Failure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}/{}: {}", self.domain, self.code, self.message)
    }
}

impl std::error::Error for Failure {}
