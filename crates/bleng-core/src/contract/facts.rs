//! Observation and failure vocabulary shared by the engine, adapters, FFI, and wire schemas.
//!
//! Declared once in `bleng-core` alongside the BLE contract DTOs so no layer has to mirror these
//! types or maintain redundant `From` conversions across crates.

#[cfg(feature = "wire")]
use serde::{Deserialize, Serialize};
#[cfg(feature = "ts")]
use ts_rs::TS;

use super::PlatformErrorDetails;

/// Which operation a `cancel` names, and the kind a host records for the submission it is waiting on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display)]
#[cfg_attr(feature = "wire", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(TS))]
#[strum(serialize_all = "camelCase")]
pub enum OperationKind {
    ScanStart,
    ScanStop,
    Connect,
    Disconnect,
    DiscoverGatt,
    ReadCharacteristic,
    WriteCharacteristic,
    ReadDescriptor,
    WriteDescriptor,
    ReadRssi,
    /// Both MTU queries: the platform reports one terminal for "ask", the caller decides whether it
    /// also requested a value.
    Mtu,
    /// Both connection PHY operations (query active PHY and request preferred PHY).
    Phy,
    SetConnectionPriority,
    RefreshGattCache,
    Bond,
    QueryDevices,
    AdoptPlatform,
    Subscribe,
    Unsubscribe,
}

/// Where in the operation path a failure was observed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(TS))]
#[strum(serialize_all = "camelCase")]
pub enum FailureDomain {
    Input,
    Submission,
    Operation,
    Observation,
    Delivery,
    Lifecycle,
}

/// Identity-free product failure: the one shape callers branch on across Rust, FFI, IPC, and TypeScript.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[cfg_attr(feature = "wire", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct OperationFailure {
    pub domain: FailureDomain,
    /// Stable and dotted (`bleng.timeout`, `delivery.pull_busy`, …). Branch on this.
    pub code: String,
    /// Raw display text. Wording may change; never use it for control flow.
    pub message: String,
    /// What the platform itself reported, when it reported anything.
    #[cfg_attr(
        feature = "wire",
        serde(rename = "platform", skip_serializing_if = "Option::is_none")
    )]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub platform_details: Option<PlatformErrorDetails>,
}

impl OperationFailure {
    pub fn new(domain: FailureDomain, code: &str, message: impl Into<String>) -> Self {
        Self {
            domain,
            code: code.to_owned(),
            message: message.into(),
            platform_details: None,
        }
    }

    pub fn input(code: &str, message: impl Into<String>) -> Self {
        Self::new(FailureDomain::Input, code, message)
    }

    pub fn operation(code: &str, message: impl Into<String>) -> Self {
        Self::new(FailureDomain::Operation, code, message)
    }

    pub fn with_platform(mut self, details: Option<Box<PlatformErrorDetails>>) -> Self {
        self.platform_details = details.map(|item| *item);
        self
    }
}

impl std::fmt::Display for OperationFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}/{}: {}", self.domain, self.code, self.message)
    }
}

impl std::error::Error for OperationFailure {}

/// How one link ended, as the engine host observed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(TS))]
#[strum(serialize_all = "camelCase")]
pub enum ConnectionEndReason {
    /// A disconnect this engine host submitted produced the terminal.
    Requested,
    /// The link ended without this engine host asking.
    Unrequested,
    /// The engine host retired, so observation ended without claiming the link is down.
    OwnerClosed,
}

/// Why a subscription stopped delivering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(TS))]
#[strum(serialize_all = "camelCase")]
pub enum NotificationEndReason {
    /// The caller disabled it, or the peer/stack did.
    Disabled,
    /// The connection ended, so the subscription cannot continue.
    ConnectionClosed,
    /// The peer's GATT database changed under the subscription's session (Service Changed).
    GattInvalidated,
    /// This owner retired.
    OwnerClosed,
}

/// One companion-presence transition.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[cfg_attr(feature = "wire", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(TS))]
pub struct CompanionPresence {
    /// Whether the associated peer is now nearby.
    pub present: bool,
    /// Owner-scoped inventory key; never the platform address.
    pub key: String,
    /// The platform's association label when it has one.
    pub local_name: Option<String>,
}
