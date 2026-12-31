//! The single typed client protocol shared by every carrier and host.
//!
//! One `ClientRequest` / `ServerFrame` vocabulary and **one** JSON text form. This crate is
//! data only: it has no runtime, no async and no framing. How bytes reach it is the carrier's
//! business —
//!
//! - Unix domain socket / stdio: a `u32` big-endian length in front of the JSON object
//!   (`bleng-server`'s `frame` module, on top of `tokio-util`'s length-delimited codec).
//! - WebSocket: one JSON object per text message ([`to_json`] / [`parse_request`]); `axum`
//!   owns that framing.
//! - A Tauri `Channel` or a UniFFI record crosses no text at all.
//!
//! Adding a field or a frame here is a protocol change: bump
//! [`PROTOCOL_VERSION`] only for incompatible ones, and keep the wire shapes
//! lossless (`u64` ids as decimal strings, bytes as base64).
//!
//! **The records on this wire are the BLE contract's own.** `bleng-core` derives serde on them
//! behind its `wire` feature, and this crate re-exports those types; there is no second copy under
//! another name and no `From` impl between two identical shapes. What lives here is only what the
//! daemon wire adds: the two halves of the conversation (`ClientRequest` / `ServerFrame`), its
//! daemon-only vocabularies ([`ErrorCategory`], [`AdoptSource`], [`Subscription`],
//! [`WireManufacturerData`], [`WireServiceData`]), and the text codec ([`to_json`],
//! [`parse_request`]). Shared IPC/wire helpers ([`ScanFilters`], [`ScanState`], [`parse_id`],
//! [`canonical_uuids`], [`base64_encode`], [`base64_decode`]) and observation facts
//! ([`OperationKind`], [`ConnectionEndReason`], [`NotificationEndReason`], [`CompanionPresence`],
//! [`OperationFailure`]) are declared once in `bleng-core` and re-exported here.
//!
//! # In this file
//!
//! 1. The contract records, observation facts, and wire helpers re-exported from `bleng-core`.
//! 2. [`ClientRequest`] / [`ServerFrame`] — the two halves of the daemon conversation.
//! 3. The daemon-wire types ([`ErrorCategory`], [`AdoptSource`], [`Subscription`],
//!    [`WireManufacturerData`], [`WireServiceData`]).
//! 4. [`to_json`] / [`parse_request`] — the text form the WebSocket carrier uses.
//!

#![deny(unsafe_code)]
//! # Parsing is lenient about unknown fields, strict about everything else
//!
//! `serde` ignores a key it does not know, so a client that misspells an optional field gets the
//! default instead of an error. That is deliberate: the version is compared **exactly** at `hello`,
//! so two halves of a connection are always one build, and strictness would buy nothing here.

use serde::{Deserialize, Serialize};
#[cfg(test)]
use ts_rs::TS;

/// The contract records, observation vocabulary, and shared wire helpers `bleng-core` declares
/// and this wire carries.
pub use bleng_core::{
    AdapterSnapshot, AdapterState, AndroidScanMode, AndroidScanOptions, AndroidScanPhy,
    AuthorizationState, BlePhy, BluetoothUuid, BondState, CancelOutcome, CharacteristicProperties,
    CodedPhyOption, CompanionPresence, ConnectionEndReason, ConnectionPriority, DeviceQueryKind,
    DeviceRecord, FailureDomain, GattCharacteristic, GattDescriptor, GattService,
    ManufacturerDataFilter, ManufacturerDataPredicate, MtuInfo, NotificationEndReason,
    NotificationMode, NotificationModeRequest, OperationFailure, OperationKind, PhyInfo, PhyMask,
    PhyPreference, Platform, PlatformErrorDetails, ScanFilterError, ScanFilters, ScanState,
    WriteType, base64_decode, base64_encode, canonical_uuids, parse_id,
};

/// Client/server wire protocol revision.
///
/// The daemon compares this **exactly** at `hello` and refuses a mismatch, so both halves of a
/// connection are always the same build. That is why any shape change bumps it — adding a frame
/// or renaming a field included — instead of negotiating compatibility that no local carrier
/// needs.
pub const PROTOCOL_VERSION: u32 = 13;

/// A supplied connect or cancel requestId is a nonempty UTF-8 string.
pub const MAX_REQUEST_ID_BYTES: usize = 64;

/// Maximum inbound client request frame size, in bytes (64 KiB).
pub const MAX_REQUEST_FRAME_BYTES: usize = 64 * 1024;

/// Maximum outbound server response frame size, in bytes (4 MiB).
///
/// Decoupled from [`MAX_REQUEST_FRAME_BYTES`] so large `Gatt` topologies or `Devices`
/// inventories never hit the inbound request cap and disconnect a client.
pub const MAX_RESPONSE_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// One client request.
///
/// The attribute verbs are **flat variants** rather than one `attribute { descriptor? }` shape:
/// each verb has a different result frame (`read` vs `descriptor_read`) and a different argument
/// set (`write` needs value + write type), so folding them together would trade an exhaustive
/// `switch` in every front end for a bag of optional fields.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ClientRequest {
    Hello {
        protocol_version: u32,
        #[serde(default)]
        client_id: Option<String>,
    },
    Status,
    /// Cancel the operation this client is waiting on.
    ///
    /// `operation` optionally names the kind: naming a *different* kind cancels nothing rather than
    /// interrupting a request the caller did not mean, and an unknown name is refused by the parser
    /// (it is not a mismatch, it is a client that does not speak this vocabulary).
    Cancel {
        /// Target only the connect with this id on this lease; never fall back on a miss.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default)]
        operation: Option<OperationKind>,
    },
    ScanStart {
        #[serde(default)]
        millis: Option<u64>,
        /// Advertisement predicates the platform applies before delivery. Omitted
        /// (or `{}`) is the unfiltered scan earlier clients sent.
        #[serde(default)]
        filters: ScanFilters,
    },
    ScanWatch,
    ScanStop,
    Connect {
        /// Opaque client id, unique per attempt on this lease. Echoed on connected or error.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        peripheral: String,
        /// Ask for a standing "connect whenever the peer appears" link instead of a
        /// one-shot attempt. A backend that cannot express it refuses with a typed
        /// error rather than silently connecting once. Defaults to a one-shot connect.
        #[serde(default)]
        auto_connect: bool,
        /// Optional operation timeout in milliseconds (clamped to 1 ms..=24 h).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_ms: Option<u32>,
    },
    Disconnect {
        connection: String,
    },
    DiscoverGatt {
        connection: String,
    },
    ReadCharacteristic {
        connection: String,
        session: String,
        characteristic: String,
    },
    WriteCharacteristic {
        connection: String,
        session: String,
        characteristic: String,
        value: String,
        write_type: WriteType,
    },
    ReadDescriptor {
        connection: String,
        session: String,
        characteristic: String,
        descriptor: String,
    },
    WriteDescriptor {
        connection: String,
        session: String,
        characteristic: String,
        descriptor: String,
        value: String,
    },
    ReadRssi {
        connection: String,
    },
    QueryMtu {
        connection: String,
    },
    RequestMtu {
        connection: String,
        mtu: u16,
    },
    QueryPhy {
        connection: String,
    },
    RequestPhy {
        connection: String,
        preference: PhyPreference,
    },
    SetConnectionPriority {
        connection: String,
        priority: ConnectionPriority,
    },
    RefreshGattCache {
        connection: String,
    },
    CreateBond {
        connection: String,
        #[serde(default)]
        pin: Option<String>,
        /// Optional operation timeout in milliseconds (defaults to 60 s for interactive pairing).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_ms: Option<u32>,
    },
    RemoveBond {
        connection: String,
    },
    QueryDevices {
        kind: DeviceQueryKind,
        #[serde(default)]
        services: Vec<String>,
    },
    /// Adopts one inventory key as an addressable peer.
    ///
    /// An inventory record is data, not a capability: adopting says "I may address this key now",
    /// and nothing is connected until a `connect` names it. The answer is `peripheral_adopted`,
    /// and a key that is not an owner-scoped decimal id is a request error.
    AdoptPeripheral {
        key: String,
    },
    /// Resolves a platform identity (an inventory record's `platform_id`) into an addressable peer,
    /// without scanning.
    ///
    /// Unlike `adopt_peripheral`, the backend asks the platform whether it knows the identity, so
    /// this touches native state. The answer is `peripheral_adopted` with the resolved key, or a
    /// typed `not_found`; nothing is connected until a `connect` names it.
    AdoptPlatform {
        platform_id: String,
    },
    Subscribe {
        connection: String,
        session: String,
        characteristic: String,
        mode: NotificationModeRequest,
    },
    Unsubscribe {
        connection: String,
        session: String,
        subscription: String,
    },
    Quit,
}

impl std::fmt::Debug for ClientRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Hello {
                protocol_version,
                client_id,
            } => f
                .debug_struct("Hello")
                .field("protocol_version", protocol_version)
                .field("client_id", client_id)
                .finish(),
            Self::Status => f.write_str("Status"),
            Self::Cancel {
                request_id,
                operation,
            } => f
                .debug_struct("Cancel")
                .field("request_id", request_id)
                .field("operation", operation)
                .finish(),
            Self::ScanStart { millis, filters } => f
                .debug_struct("ScanStart")
                .field("millis", millis)
                .field("filters", filters)
                .finish(),
            Self::ScanWatch => f.write_str("ScanWatch"),
            Self::ScanStop => f.write_str("ScanStop"),
            Self::Connect {
                request_id,
                peripheral,
                auto_connect,
                timeout_ms,
            } => f
                .debug_struct("Connect")
                .field("request_id", request_id)
                .field("peripheral", peripheral)
                .field("auto_connect", auto_connect)
                .field("timeout_ms", timeout_ms)
                .finish(),
            Self::Disconnect { connection } => f
                .debug_struct("Disconnect")
                .field("connection", connection)
                .finish(),
            Self::DiscoverGatt { connection } => f
                .debug_struct("DiscoverGatt")
                .field("connection", connection)
                .finish(),
            Self::ReadCharacteristic {
                connection,
                session,
                characteristic,
            } => f
                .debug_struct("ReadCharacteristic")
                .field("connection", connection)
                .field("session", session)
                .field("characteristic", characteristic)
                .finish(),
            Self::WriteCharacteristic {
                connection,
                session,
                characteristic,
                value,
                write_type,
            } => f
                .debug_struct("WriteCharacteristic")
                .field("connection", connection)
                .field("session", session)
                .field("characteristic", characteristic)
                .field("value", value)
                .field("write_type", write_type)
                .finish(),
            Self::ReadDescriptor {
                connection,
                session,
                characteristic,
                descriptor,
            } => f
                .debug_struct("ReadDescriptor")
                .field("connection", connection)
                .field("session", session)
                .field("characteristic", characteristic)
                .field("descriptor", descriptor)
                .finish(),
            Self::WriteDescriptor {
                connection,
                session,
                characteristic,
                descriptor,
                value,
            } => f
                .debug_struct("WriteDescriptor")
                .field("connection", connection)
                .field("session", session)
                .field("characteristic", characteristic)
                .field("descriptor", descriptor)
                .field("value", value)
                .finish(),
            Self::ReadRssi { connection } => f
                .debug_struct("ReadRssi")
                .field("connection", connection)
                .finish(),
            Self::QueryMtu { connection } => f
                .debug_struct("QueryMtu")
                .field("connection", connection)
                .finish(),
            Self::RequestMtu { connection, mtu } => f
                .debug_struct("RequestMtu")
                .field("connection", connection)
                .field("mtu", mtu)
                .finish(),
            Self::QueryPhy { connection } => f
                .debug_struct("QueryPhy")
                .field("connection", connection)
                .finish(),
            Self::RequestPhy {
                connection,
                preference,
            } => f
                .debug_struct("RequestPhy")
                .field("connection", connection)
                .field("preference", preference)
                .finish(),
            Self::SetConnectionPriority {
                connection,
                priority,
            } => f
                .debug_struct("SetConnectionPriority")
                .field("connection", connection)
                .field("priority", priority)
                .finish(),
            Self::RefreshGattCache { connection } => f
                .debug_struct("RefreshGattCache")
                .field("connection", connection)
                .finish(),
            Self::CreateBond {
                connection,
                pin,
                timeout_ms,
            } => f
                .debug_struct("CreateBond")
                .field("connection", connection)
                .field("pin", &pin.as_ref().map(|_| "<redacted>"))
                .field("timeout_ms", timeout_ms)
                .finish(),
            Self::RemoveBond { connection } => f
                .debug_struct("RemoveBond")
                .field("connection", connection)
                .finish(),
            Self::QueryDevices { kind, services } => f
                .debug_struct("QueryDevices")
                .field("kind", kind)
                .field("services", services)
                .finish(),
            Self::AdoptPeripheral { key } => {
                f.debug_struct("AdoptPeripheral").field("key", key).finish()
            }
            Self::AdoptPlatform { platform_id } => f
                .debug_struct("AdoptPlatform")
                .field("platform_id", platform_id)
                .finish(),
            Self::Subscribe {
                connection,
                session,
                characteristic,
                mode,
            } => f
                .debug_struct("Subscribe")
                .field("connection", connection)
                .field("session", session)
                .field("characteristic", characteristic)
                .field("mode", mode)
                .finish(),
            Self::Unsubscribe {
                connection,
                session,
                subscription,
            } => f
                .debug_struct("Unsubscribe")
                .field("connection", connection)
                .field("session", session)
                .field("subscription", subscription)
                .finish(),
            Self::Quit => f.write_str("Quit"),
        }
    }
}

impl ClientRequest {
    /// A scan request with an explicit window and no advertisement filters.
    ///
    /// Omitted filters are the unfiltered scan, which is what a caller that matches
    /// peers itself (the CLI's `--name` substring) asks for.
    pub fn scan(millis: Option<u64>) -> Self {
        Self::ScanStart {
            millis,
            filters: ScanFilters::default(),
        }
    }
}

/// One server frame.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ServerFrame {
    /// The lease handshake: what this daemon is, and what the lease still owns.
    Hello {
        protocol_version: u32,
        contract_version: u32,
        /// Assembly provenance: `fake`, `apple`, `android`, or `custom` for injected or unknown
        /// backends. Never a caller-supplied label or device identifier.
        backend: String,
        /// Platform reported by the backend, independent of how it was assembled.
        platform: Platform,
        /// The adapter this daemon is driving — the same [`AdapterSnapshot`] the `adapter` frame
        /// carries, so a client holds one shape for "what the radio is" and one handler for both.
        adapter: AdapterSnapshot,
        client_id: String,
        scan: ScanState,
        /// Connections this lease still owns (non-empty after a reattach).
        connections: Vec<String>,
        /// Subscriptions this lease still owns; the GATT topology itself is not
        /// restorable and must be re-discovered.
        subscriptions: Vec<Subscription>,
    },
    ScanStarted {
        session: String,
    },
    Watching {
        session: String,
    },
    Busy {
        owner: String,
    },
    Event {
        peripheral: String,
        rssi: Option<i16>,
        name: Option<String>,
        services: Vec<String>,
        #[serde(default)]
        manufacturer_data: Vec<WireManufacturerData>,
        #[serde(default)]
        service_data: Vec<WireServiceData>,
        #[serde(default)]
        connectable: Option<bool>,
    },
    ScanDone {
        session: String,
        /// A failed scan, lost observation, or unconfirmed stop. Absent on a clean end.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        failure: Option<OperationFailure>,
    },
    StopRequested {
        session: String,
    },
    Connected {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        connection: String,
    },
    Disconnected {
        connection: String,
    },
    /// How one link ended, as the engine host observed it.
    ConnectionEnded {
        connection: String,
        reason: ConnectionEndReason,
        message: Option<String>,
    },
    Gatt {
        connection: String,
        session: String,
        services: Vec<GattService>,
    },
    /// Discard this connection's matching GATT session and rediscover before further I/O.
    GattInvalidated {
        connection: String,
        session: String,
    },
    Read {
        connection: String,
        session: String,
        characteristic: String,
        value: String,
    },
    Written {
        connection: String,
        session: String,
        characteristic: String,
    },
    DescriptorRead {
        connection: String,
        session: String,
        characteristic: String,
        descriptor: String,
        value: String,
    },
    DescriptorWritten {
        connection: String,
        session: String,
        characteristic: String,
        descriptor: String,
    },
    Rssi {
        connection: String,
        rssi: i16,
    },
    Mtu {
        connection: String,
        #[serde(flatten)]
        info: MtuInfo,
    },
    Phy {
        connection: String,
        #[serde(flatten)]
        info: PhyInfo,
    },
    PrioritySet {
        connection: String,
        priority: ConnectionPriority,
    },
    GattCacheRefreshed {
        connection: String,
    },
    BondState {
        connection: String,
        state: BondState,
    },
    Devices {
        kind: DeviceQueryKind,
        devices: Vec<DeviceRecord>,
    },
    /// One inventory key a client adopted, so it may address that peer explicitly.
    ///
    /// A receipt, not a link: nothing is connected, and `connect` still has to be asked for. It
    /// exists because an inventory record is *data*, and the step from "a record in a list" to "a
    /// peer I may address" deserves to be explicit on every carrier — a scan advertisement and a
    /// restored inventory entry are not the same kind of handle.
    ///
    /// `source` says which request this answers: a client that issued both `adopt_peripheral` and
    /// `adopt_platform` cannot otherwise tell a local admission from a backend resolution without
    /// relying on ordering.
    PeripheralAdopted {
        peripheral: String,
        source: AdoptSource,
    },
    /// One adapter snapshot.
    Adapter {
        /// One adapter snapshot: the same struct `hello` carries and a host returns from
        /// `initialize`.
        adapter: AdapterSnapshot,
    },
    Subscribed {
        connection: String,
        session: String,
        characteristic: String,
        subscription: String,
        /// What the peer actually enabled. `None` means the platform reported no mode; it can
        /// never be `platformDefault`, which is a request-side choice, not an observation.
        actual_mode: Option<NotificationMode>,
    },
    Unsubscribed {
        subscription: String,
    },
    Notification {
        connection: String,
        session: String,
        characteristic: String,
        /// A disabled lane may still be draining after the same attribute is subscribed again.
        subscription: String,
        value: String,
    },
    /// Why a subscription stopped delivering.
    NotificationEnded {
        subscription: String,
        reason: NotificationEndReason,
    },
    /// The answer to `cancel`: what was in flight, and the platform's typed answer. The operation's
    /// own terminal still follows — cancelling is a request, never a fabricated result.
    CancelResult {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        operation: Option<OperationKind>,
        outcome: CancelOutcome,
    },
    /// A failure at whichever boundary answered it.
    ///
    /// `category` is this crate's closed boundary set — *who* answered — so a front end can switch
    /// on it (the dashboard treats `protocol` and `identity` as fatal) and the Rust side cannot
    /// invent a spelling. `domain` is the shared failure projection's own axis
    /// (`submission`, `operation`, `delivery`, `lifecycle`, `input`, …) — the same word a Tauri
    /// window and the React Native bridge report, so a client can tell a refused submission from a
    /// failed terminal without parsing `code`. `code` is the producer's finer word (`bleng.timeout`,
    /// `delivery.pull_busy`, `central.busy`, `scan_active`, …), deliberately open.
    /// `platform` is the platform's own diagnosis when it gave one; it is the same record a Tauri
    /// or React Native failure carries.
    Error {
        /// Terminal failure of this connect attempt.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        /// A failed cancellation is not the connect's terminal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cancel_request_id: Option<String>,
        category: ErrorCategory,
        #[serde(flatten)]
        failure: OperationFailure,
    },
    Bye,
}

impl ServerFrame {
    pub fn error(category: ErrorCategory, failure: OperationFailure) -> Self {
        Self::Error {
            request_id: None,
            cancel_request_id: None,
            category,
            failure,
        }
    }

    pub fn with_connect_id(mut self, id: Option<String>) -> Self {
        if let Self::Error { request_id, .. } = &mut self {
            *request_id = id;
        }
        self
    }

    pub fn protocol_error(message: impl Into<String>) -> Self {
        Self::error(
            ErrorCategory::Protocol,
            OperationFailure::new(FailureDomain::Input, "protocol", message),
        )
    }

    pub fn request_error(message: impl Into<String>) -> Self {
        Self::error(
            ErrorCategory::Request,
            OperationFailure::new(FailureDomain::Input, "request", message),
        )
    }

    pub fn identity_error(message: impl Into<String>) -> Self {
        Self::error(
            ErrorCategory::Identity,
            OperationFailure::new(FailureDomain::Lifecycle, "identity", message),
        )
    }
}

/// Wire form of manufacturer-specific advertising data (payload base64-encoded).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct WireManufacturerData {
    pub company_id: u16,
    pub payload: String,
}

/// Wire form of service-associated advertising data (payload base64-encoded).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct WireServiceData {
    pub service_uuid: BluetoothUuid,
    pub payload: String,
}

/// One subscription a reattached lease still owns.
///
/// The wire names the four ids a client needs to pull and retire the lane; the lane itself is the
/// host's, which is why this record is not the contract's `NotificationSubscription`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    pub connection: String,
    pub session: String,
    pub characteristic: String,
    pub subscription: String,
}

/// Which boundary answered an `error` frame.
///
/// One axis only: the boundary, not the request family. The family and the operation path are
/// `code` (`bleng.operation.gatt`, `central.busy`, …) and `domain`, so a client
/// that reads this never has to guess whether `connect` meant "a connect submission" or "a connect
/// terminal". `Request` is the daemon's own request validation, `Host` the host/engine behind it,
/// and `Adapter` a product adapter that projected one of its own failures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
#[strum(serialize_all = "camelCase")]
pub enum ErrorCategory {
    /// The two halves disagree about the wire itself: a version mismatch, an unparseable request,
    /// a frame that is not one of ours.
    Protocol,
    /// A client id that names a different live lease.
    Identity,
    /// The daemon could not use a well-formed request: a bad id, an unusable scan filter, a value
    /// that is not canonical base64, a scan that is not running or not owned by this client.
    Request,
    /// The host or engine behind the daemon refused or failed the request.
    Host,
    /// An adapter projected one of its own failures onto the frame; `code` carries its vocabulary.
    Adapter,
}

/// Which adoption request produced a `peripheral_adopted` receipt.
///
/// The two requests are different facts: `adopt_peripheral` is local (the client already held the
/// key), while `adopt_platform` is the backend's answer about native state. The frame carries the
/// distinction so no client has to infer it from the order requests were sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
#[strum(serialize_all = "camelCase")]
pub enum AdoptSource {
    /// `adopt_peripheral`: the client named an owner-scoped key it already had.
    Key,
    /// `adopt_platform`: the backend resolved a platform identity to a key.
    Platform,
}

/// Serializes one protocol value as text (the WebSocket carrier sends exactly
/// this for server frames).
pub fn to_json<T: Serialize + ?Sized>(value: &T) -> String {
    // Every frame is strings, integers, booleans and nested records: no map with non-string keys,
    // no non-finite float, nothing a serializer can refuse. A `Result` here would push an
    // impossible branch into every carrier.
    serde_json::to_string(value).expect("serializing a protocol frame cannot fail")
}

/// Parses one text/binary WebSocket message as a request.
///
/// The error is `serde_json`'s own: this function owns *which* shape a message has, not what a
/// carrier does with a message that has none. A byte-stream carrier wraps it in its own
/// `FrameError` together with its length-prefix failures (`bleng-server`), and the WebSocket
/// carrier reports it as a protocol `Error` and closes that session.
pub fn parse_request(text: &str) -> Result<ClientRequest, serde_json::Error> {
    serde_json::from_str(text)
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "export_tests.rs"]
mod export_tests;
