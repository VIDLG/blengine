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
//! This is not the public BLE ABI. It is the desktop client protocol: the daemon's
//! carriers (UDS, stdio, loopback WebSocket) and the Tauri plugin all speak it, so
//! the DTOs exist exactly once.
//!
//! # In this file
//!
//! 1. [`ClientRequest`] / [`ServerFrame`] — the two halves of the conversation.
//! 2. [`ScanFilters`] and [`ScanFilters::scan_options`] — client predicates → platform.
//! 3. The wire vocabulary: every closed set on this wire is an enum here, and `serde` and
//!    `Display` spell each variant the same way (one test pins that). The two facts owned by
//!    `bleng-supervisor` ([`ConnectionEndByDto`], [`NotificationEndReasonDto`]) are declared here
//!    too; `bleng-host` supplies their conversion, because a schema must not depend on a runtime.
//! 4. The DTO projection ([`GattServiceDto`], [`DeviceDto`], [`AdapterDto`], [`project_gatt`]) —
//!    the contract types carry no serde, so this is where they cross into JSON. [`AdapterDto`] is
//!    the one snapshot a frame (`Adapter`, flattened) and a host's command result both carry.
//! 5. [`to_json`] / [`parse_request`] — the text form the WebSocket carrier uses.
//! 6. [`base64_encode`] / [`base64_decode`] — bytes on the wire.
//!
//! # Parsing is lenient about unknown fields, strict about everything else
//!
//! `serde` ignores a key it does not know, so a client that misspells an optional field gets the
//! default instead of an error. That is deliberate: the version is compared **exactly** at `hello`,
//! so two halves of a connection are always one build, and strictness would buy nothing here —
//! `#[serde(deny_unknown_fields)]` cannot be combined with the flattened adapter snapshot anyway.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use blehub::{
    AdapterSnapshot, AdapterState, AuthorizationState, BluetoothUuid, BondState,
    CharacteristicProperties, ConnectionPriority, DeviceQueryKind, DeviceRecord,
    GattCharacteristic, GattDatabase, GattDescriptor, GattService, ManufacturerDataFilter,
    NotificationMode, NotificationModeRequest, Platform, PlatformErrorDetails, ScanOptions,
    WriteType,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Client/server wire protocol revision.
///
/// The daemon compares this **exactly** at `hello` and refuses a mismatch, so both halves of a
/// connection are always the same build. That is why any shape change bumps it — adding a frame
/// or renaming a field included — instead of negotiating compatibility that no local carrier
/// needs.
pub const PROTOCOL_VERSION: u32 = 5;

/// The largest single message any carrier accepts, in bytes.
///
/// It is a property of the wire, not of one codec: the byte-stream framer refuses a longer length
/// prefix, the WebSocket carrier sets it as the message bound, and a client that would build a
/// larger request is expected to refuse locally instead of sending it. One constant keeps those
/// three answers from drifting apart.
pub const MAX_FRAME_BYTES: usize = 64 * 1024;

/// One client request.
///
/// The attribute verbs are **flat variants** rather than one `attribute { descriptor? }` shape:
/// each verb has a different result frame (`read` vs `descriptor_read`) and a different argument
/// set (`write` needs value + write type), so folding them together would trade an exhaustive
/// `switch` in every front end for a bag of optional fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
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
        #[serde(default)]
        operation: Option<OperationKindDto>,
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
        peripheral: String,
        /// Ask for a standing "connect whenever the peer appears" link instead of a
        /// one-shot attempt. A backend that cannot express it refuses with a typed
        /// error rather than silently connecting once. Defaults to a one-shot connect.
        #[serde(default)]
        auto_connect: bool,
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
        write_type: WriteTypeDto,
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
    SetConnectionPriority {
        connection: String,
        priority: ConnectionPriorityDto,
    },
    RefreshGattCache {
        connection: String,
    },
    CreateBond {
        connection: String,
        #[serde(default)]
        pin: Option<String>,
    },
    RemoveBond {
        connection: String,
    },
    QueryDevices {
        kind: DeviceQueryKindDto,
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
    /// Ask the platform to associate a companion device (Android's companion-device
    /// manager). A platform without that model refuses with a typed error; the receipt is
    /// not a device and not a link, and `query_devices{kind: companion}` is the list.
    AssociateCompanion {
        #[serde(default)]
        service_uuids: Vec<String>,
        #[serde(default)]
        display_name: Option<String>,
    },
    SetAdapterEnabled {
        enabled: bool,
    },
    Subscribe {
        connection: String,
        session: String,
        characteristic: String,
        mode: NotificationModeDto,
    },
    Unsubscribe {
        connection: String,
        session: String,
        subscription: String,
    },
    Quit,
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerFrame {
    /// The lease handshake: what this daemon is, and what the lease still owns.
    Hello {
        protocol_version: u32,
        contract_version: u32,
        /// The backend's **platform**, not the adapter's assembly choice (`fake`, `apple` in
        /// `bleng-host`): a fake backend still reports a real platform, and a log line that says
        /// "apple" may be either one. Keeping the two vocabularies separate is deliberate.
        platform: PlatformDto,
        /// The adapter this daemon is driving — the same [`AdapterDto`] the `adapter` frame
        /// carries, so a client holds one shape for "what the radio is" and one handler for both.
        adapter: AdapterDto,
        client_id: String,
        scan: ScanState,
        /// Connections this lease still owns (non-empty after a reattach).
        connections: Vec<String>,
        /// Subscriptions this lease still owns; the GATT topology itself is not
        /// restorable and must be re-discovered.
        subscriptions: Vec<SubscriptionDto>,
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
    },
    ScanDone {
        session: String,
    },
    StopRequested {
        session: String,
    },
    Connected {
        connection: String,
    },
    Disconnected {
        connection: String,
    },
    /// How one link ended, as the engine host observed it.
    ConnectionEnded {
        connection: String,
        by: ConnectionEndByDto,
        message: Option<String>,
    },
    Gatt {
        connection: String,
        session: String,
        services: Vec<GattServiceDto>,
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
        mtu: Option<u16>,
        max_write_with_response: Option<u16>,
        max_write_without_response: Option<u16>,
    },
    PrioritySet {
        connection: String,
        priority: ConnectionPriorityDto,
    },
    GattCacheRefreshed {
        connection: String,
    },
    BondState {
        connection: String,
        state: BondStateDto,
    },
    Devices {
        kind: DeviceQueryKindDto,
        devices: Vec<DeviceDto>,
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
        source: AdoptSourceDto,
    },
    /// The platform accepted a companion association request. Not a present device.
    CompanionAssociated,
    /// One adapter snapshot. `AdapterSet` is only acceptance; this is the state.
    Adapter {
        /// One adapter snapshot: the same struct `hello` carries and a host returns from
        /// `initialize`.
        adapter: AdapterDto,
    },
    AdapterSet {
        enabled: bool,
    },
    Subscribed {
        connection: String,
        session: String,
        characteristic: String,
        subscription: String,
        /// What the peer actually enabled. `None` means the platform reported no mode; it can
        /// never be `platform_default`, which is a request-side choice, not an observation.
        actual_mode: Option<NotificationModeStateDto>,
    },
    Unsubscribed {
        subscription: String,
    },
    Notification {
        connection: String,
        session: String,
        characteristic: String,
        value: String,
    },
    /// Why a subscription stopped delivering.
    NotificationEnded {
        subscription: String,
        reason: NotificationEndReasonDto,
    },
    /// The answer to `cancel`: what was in flight, and whether the platform accepted the
    /// cancellation. The operation's own terminal still follows — cancelling is a request,
    /// never a fabricated result.
    CancelResult {
        operation: Option<OperationKindDto>,
        cancelled: bool,
    },
    /// A failure at whichever boundary answered it.
    ///
    /// Two fields, two kinds of vocabulary. `category` is this crate's closed set — *which
    /// boundary* answered — so a front end can switch on it (the dashboard treats `protocol` and
    /// `identity` as fatal) and the Rust side cannot invent a spelling. `code` is the boundary's
    /// own finer code when it has one (`scan_active`, `invalid_filter`, …), deliberately open: an
    /// adapter projects its typed command failures here, and those codes are not the daemon's
    /// vocabulary. `code` is `None` when the message already says it all.
    Error {
        category: ErrorCategoryDto,
        code: Option<String>,
        message: String,
    },
    Bye,
}

/// Whether a scan is running, and under which session.
///
/// Tagged like every other enum on this wire (`{"state":"idle"}` / `{"state":"active", …}`) so a
/// consumer discriminates on one field with `switch (scan.state)` instead of a `typeof` test for
/// "string or object". A bare `"idle"` used to be the one exception; it cost every reader a type
/// guard for no benefit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ScanState {
    Idle,
    Active { session: String },
}

/// Advertisement predicates a client asks the platform to apply to a scan.
///
/// These reach the backend's scan predicate, not a client-side post-filter: a peer
/// the radio excludes never becomes an `event` frame, so a caller cannot mistake a
/// filter for a truncation of the delivered stream. Every field is optional and an
/// absent field adds no predicate, which makes the empty value exactly the
/// unfiltered scan earlier clients already sent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ScanFilters {
    /// Require at least one of these service UUIDs (16/32/128-bit text).
    #[serde(default)]
    pub service_uuids: Vec<String>,
    /// Require the advertised local name to start with this prefix.
    #[serde(default)]
    pub name_prefix: Option<String>,
    /// Require this exact local name.
    #[serde(default)]
    pub exact_name: Option<String>,
    /// Require an advertisement RSSI at or above this value. An advertisement that
    /// carries no RSSI never matches.
    #[serde(default)]
    pub min_rssi: Option<i16>,
    /// Require manufacturer data from this company.
    #[serde(default)]
    pub company_id: Option<u16>,
    /// Require this manufacturer-data predicate (a prefix, or masked equality).
    #[serde(default)]
    pub manufacturer_data: Option<ManufacturerDataFilterDto>,
    /// Report one device more than once instead of collapsing duplicates.
    #[serde(default)]
    pub allow_duplicates: bool,
}

/// A manufacturer-data predicate in wire form: `data` and `mask` are base64.
///
/// A mask must be exactly as long as `data`; that rule lives in the BLE contract,
/// so the daemon reports it as a request error instead of silently comparing fewer
/// bytes than the caller asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ManufacturerDataFilterDto {
    pub company_id: u16,
    pub data: String,
    #[serde(default)]
    pub mask: Option<String>,
}

/// Why a client's advertisement filter cannot become a platform predicate.
///
/// Typed, because the three boundaries that see it (the daemon's request error, the CLI's usage
/// error and the Tauri adapter's `invalid_filter`) each need a stable reason, not a sentence to
/// re-parse. The mask-length rule is *not* here: it lives in the BLE contract, which validates the
/// command it receives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanFilterError {
    /// A service UUID the platform could not canonicalize.
    InvalidUuid(String),
    /// A manufacturer-data field that is not canonical base64.
    BadBase64 { field: &'static str },
}

impl std::fmt::Display for ScanFilterError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidUuid(uuid) => write!(formatter, "`{uuid}` is not a valid Bluetooth UUID"),
            Self::BadBase64 { field } => {
                write!(
                    formatter,
                    "manufacturer_data.{field} is not canonical base64"
                )
            }
        }
    }
}

impl std::error::Error for ScanFilterError {}

impl ScanFilters {
    /// The scan predicate these filters describe.
    ///
    /// The returned error is a caller-facing detail: the daemon forwards it as a request error
    /// frame, so an unusable filter never degrades into an unfiltered scan.
    pub fn scan_options(&self) -> Result<ScanOptions, ScanFilterError> {
        let mut options = ScanOptions {
            name_prefix: self.name_prefix.clone(),
            exact_name: self.exact_name.clone(),
            min_rssi: self.min_rssi,
            company_id: self.company_id,
            allow_duplicates: self.allow_duplicates,
            ..ScanOptions::default()
        };
        for service in &self.service_uuids {
            let uuid = BluetoothUuid::canonicalize(service)
                .ok_or_else(|| ScanFilterError::InvalidUuid(service.clone()))?;
            options.service_uuids.push(uuid);
        }
        if let Some(filter) = &self.manufacturer_data {
            let data =
                base64_decode(&filter.data).ok_or(ScanFilterError::BadBase64 { field: "data" })?;
            let mask = match &filter.mask {
                Some(mask) => {
                    Some(base64_decode(mask).ok_or(ScanFilterError::BadBase64 { field: "mask" })?)
                }
                None => None,
            };
            options.manufacturer_data = Some(ManufacturerDataFilter {
                company_id: filter.company_id,
                data,
                mask,
            });
        }
        Ok(options)
    }
}

/// Canonicalize every UUID a caller sent, or name the first one that is not a UUID.
///
/// Three requests carry a UUID list (scan filters, a device query, a companion association) and
/// three carriers answer them (the daemon, a Rust host, a window); one sentence and one rule keep
/// those from drifting into "silently skipped" on one side.
pub fn canonical_uuids(values: &[String]) -> Result<Vec<BluetoothUuid>, String> {
    values
        .iter()
        .map(|value| {
            BluetoothUuid::canonicalize(value)
                .ok_or_else(|| format!("`{value}` is not a valid Bluetooth UUID"))
        })
        .collect()
}

/// Parse one decimal wire id, naming the field that was wrong.
///
/// Ids cross the wire as decimal strings (`u64` in JSON is a hazard in every JS runtime), so every
/// carrier needs the same refusal.
pub fn parse_id(field: &str, value: &str) -> Result<u64, String> {
    value
        .parse()
        .map_err(|_| format!("`{field}` `{value}` is not a decimal id"))
}

/// One adapter snapshot: the radio's power, what the platform authorises, and its name.
///
/// The one DTO here that a frame **and** a host's typed command result both carry, which is why it
/// is a struct: a window's `initialize` answer and the `adapter` frame are the same fact, and an
/// adapter returns this type instead of mirroring its fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AdapterDto {
    pub state: AdapterStateDto,
    pub scan_authorization: AuthorizationStateDto,
    pub connection_authorization: AuthorizationStateDto,
    /// The platform's own name for the adapter, when it reports one.
    pub name: Option<String>,
}

impl Default for AdapterDto {
    /// Nothing observed yet: an unknown radio with undetermined authorizations.
    ///
    /// What a lease reports before the owner's first adapter observation. Naming it makes the two
    /// places that need it (a `hello` with no snapshot, a client's initial state) the same answer.
    fn default() -> Self {
        Self {
            state: AdapterStateDto::Unknown,
            scan_authorization: AuthorizationStateDto::NotDetermined,
            connection_authorization: AuthorizationStateDto::NotDetermined,
            name: None,
        }
    }
}

impl From<&AdapterSnapshot> for AdapterDto {
    /// Destructured on purpose: a field added to the contract's snapshot must be answered here,
    /// not silently left out of what a client sees.
    fn from(snapshot: &AdapterSnapshot) -> Self {
        let AdapterSnapshot {
            state,
            scan_authorization,
            connection_authorization,
            name,
        } = snapshot;
        Self {
            state: (*state).into(),
            scan_authorization: (*scan_authorization).into(),
            connection_authorization: (*connection_authorization).into(),
            name: name.clone(),
        }
    }
}

/// One subscription a reattached lease still owns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SubscriptionDto {
    pub connection: String,
    pub session: String,
    pub characteristic: String,
    pub subscription: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum WriteTypeDto {
    WithResponse,
    WithoutResponse,
}

impl From<WriteTypeDto> for WriteType {
    fn from(value: WriteTypeDto) -> Self {
        match value {
            WriteTypeDto::WithResponse => Self::WithResponse,
            WriteTypeDto::WithoutResponse => Self::WithoutResponse,
        }
    }
}

impl std::fmt::Display for WriteTypeDto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::WithResponse => "with_response",
            Self::WithoutResponse => "without_response",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum NotificationModeDto {
    PlatformDefault,
    Notification,
    Indication,
}

impl std::fmt::Display for NotificationModeDto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::PlatformDefault => "platform_default",
            Self::Notification => "notification",
            Self::Indication => "indication",
        })
    }
}

impl From<NotificationModeDto> for NotificationModeRequest {
    fn from(value: NotificationModeDto) -> Self {
        match value {
            NotificationModeDto::PlatformDefault => Self::PlatformDefault,
            NotificationModeDto::Notification => Self::RequireNotification,
            NotificationModeDto::Indication => Self::RequireIndication,
        }
    }
}

/// A mode the peer actually enabled.
///
/// Distinct from [`NotificationModeDto`], which is a *request* and may say `platform_default`:
/// that is a choice, never an observation, so an answer that could carry it would describe a state
/// that cannot exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum NotificationModeStateDto {
    Notification,
    Indication,
}

impl From<NotificationMode> for NotificationModeStateDto {
    fn from(value: NotificationMode) -> Self {
        match value {
            NotificationMode::Notification => Self::Notification,
            NotificationMode::Indication => Self::Indication,
        }
    }
}

impl std::fmt::Display for NotificationModeStateDto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Notification => "notification",
            Self::Indication => "indication",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionPriorityDto {
    Balanced,
    High,
    LowPower,
}

impl From<ConnectionPriorityDto> for ConnectionPriority {
    fn from(value: ConnectionPriorityDto) -> Self {
        match value {
            ConnectionPriorityDto::Balanced => Self::Balanced,
            ConnectionPriorityDto::High => Self::High,
            ConnectionPriorityDto::LowPower => Self::LowPower,
        }
    }
}

impl From<ConnectionPriority> for ConnectionPriorityDto {
    fn from(value: ConnectionPriority) -> Self {
        match value {
            ConnectionPriority::Balanced => Self::Balanced,
            ConnectionPriority::High => Self::High,
            ConnectionPriority::LowPower => Self::LowPower,
        }
    }
}

impl std::fmt::Display for ConnectionPriorityDto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Balanced => "balanced",
            Self::High => "high",
            Self::LowPower => "low_power",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum DeviceQueryKindDto {
    Connected,
    Bonded,
    Companion,
}

impl From<DeviceQueryKindDto> for DeviceQueryKind {
    fn from(value: DeviceQueryKindDto) -> Self {
        match value {
            DeviceQueryKindDto::Connected => Self::Connected,
            DeviceQueryKindDto::Bonded => Self::Bonded,
            DeviceQueryKindDto::Companion => Self::Companion,
        }
    }
}

impl From<DeviceQueryKind> for DeviceQueryKindDto {
    fn from(value: DeviceQueryKind) -> Self {
        match value {
            DeviceQueryKind::Connected => Self::Connected,
            DeviceQueryKind::Bonded => Self::Bonded,
            DeviceQueryKind::Companion => Self::Companion,
        }
    }
}

impl std::fmt::Display for DeviceQueryKindDto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Connected => "connected",
            Self::Bonded => "bonded",
            Self::Companion => "companion",
        })
    }
}

/// Which boundary answered an `error` frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCategoryDto {
    /// The two halves disagree about the wire itself: a version mismatch, an unparseable request,
    /// a frame that is not one of ours.
    Protocol,
    /// A client id that names a different live lease.
    Identity,
    /// A request that was well formed but unusable: a bad id, an unusable scan filter, a value
    /// that is not canonical base64.
    Request,
    /// A connect failed at the engine or platform boundary.
    Connect,
    /// A subscription could not be enabled, or its delivery failed.
    Notify,
    /// The scan lane refused: busy, unknown session, a start that failed.
    Scan,
    /// The host or engine refused: an unavailable owner, a typed host error.
    Host,
    /// An adapter refused a typed command; `code` carries that adapter's own code.
    Adapter,
}

impl std::fmt::Display for ErrorCategoryDto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Protocol => "protocol",
            Self::Identity => "identity",
            Self::Request => "request",
            Self::Connect => "connect",
            Self::Notify => "notify",
            Self::Scan => "scan",
            Self::Host => "host",
            Self::Adapter => "adapter",
        })
    }
}

/// How one link ended, as the engine host observed it.
///
/// The vocabulary is `bleng-supervisor`'s, so this crate cannot offer `From<ConnectionEndBy>` — that
/// would make the schema depend on the runtime crate. `bleng-host` maps it (`connection_end_by`),
/// which is where a client-side host already meets both types. The wire still carries a closed set,
/// so a front end switches on three words instead of matching strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionEndByDto {
    /// A disconnect this engine host submitted produced the terminal.
    Operator,
    /// The link ended without this engine host asking: the peer, the local stack or an adapter
    /// reset are all possible, and a reported platform error is the only further evidence.
    Unrequested,
    /// The engine host retired, so observation ended. This is the end of *observation*, not
    /// evidence that the link is down.
    Owner,
}

impl std::fmt::Display for ConnectionEndByDto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Operator => "operator",
            Self::Unrequested => "unrequested",
            Self::Owner => "owner",
        })
    }
}

/// Which operation a `cancel` names, in the engine host's vocabulary.
///
/// One arm per BLeng operation a host can submit. The kind is stated by the host method that
/// submits the operation — the one place that knows — and recorded with the handle, so the mapping
/// lives at `bleng_host::OperationSlot::record` rather than in a match over operation types, for
/// the same layering reason as [`ConnectionEndByDto`] (`bleng` must not depend on this crate).
/// Typed rather than a string because a front end branches on it: the dashboard tracks the
/// operation it is waiting for and sends its kind back with `cancel`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum OperationKindDto {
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
    /// Both MTU queries: the platform reports one terminal for "ask", the caller decides whether
    /// it also requested a value.
    Mtu,
    SetConnectionPriority,
    RefreshGattCache,
    Bond,
    QueryDevices,
    AdoptPlatform,
    AssociateCompanion,
    SetAdapterEnabled,
    Subscribe,
    Unsubscribe,
}

impl std::fmt::Display for OperationKindDto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::ScanStart => "scan_start",
            Self::ScanStop => "scan_stop",
            Self::Connect => "connect",
            Self::Disconnect => "disconnect",
            Self::DiscoverGatt => "discover_gatt",
            Self::ReadCharacteristic => "read_characteristic",
            Self::WriteCharacteristic => "write_characteristic",
            Self::ReadDescriptor => "read_descriptor",
            Self::WriteDescriptor => "write_descriptor",
            Self::ReadRssi => "read_rssi",
            Self::Mtu => "mtu",
            Self::SetConnectionPriority => "set_connection_priority",
            Self::RefreshGattCache => "refresh_gatt_cache",
            Self::Bond => "bond",
            Self::QueryDevices => "query_devices",
            Self::AdoptPlatform => "adopt_platform",
            Self::AssociateCompanion => "associate_companion",
            Self::SetAdapterEnabled => "set_adapter_enabled",
            Self::Subscribe => "subscribe",
            Self::Unsubscribe => "unsubscribe",
        })
    }
}

/// Why a subscription stopped delivering, in the engine host's own vocabulary.
///
/// Mapped by `bleng-host` (`notification_end_reason`) for the same layering reason as
/// [`ConnectionEndByDto`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum NotificationEndReasonDto {
    /// The caller disabled it, or the peer/stack did.
    Disabled,
    /// The connection ended, so the subscription cannot continue.
    ConnectionClosed,
    /// This owner retired.
    OwnerClosed,
}

impl std::fmt::Display for NotificationEndReasonDto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Disabled => "disabled",
            Self::ConnectionClosed => "connection_closed",
            Self::OwnerClosed => "owner_closed",
        })
    }
}

/// A link's bond state, as the platform reported it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum BondStateDto {
    None,
    Bonding,
    Bonded,
}

impl From<BondState> for BondStateDto {
    fn from(value: BondState) -> Self {
        match value {
            BondState::None => Self::None,
            BondState::Bonding => Self::Bonding,
            BondState::Bonded => Self::Bonded,
        }
    }
}

impl std::fmt::Display for BondStateDto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::None => "none",
            Self::Bonding => "bonding",
            Self::Bonded => "bonded",
        })
    }
}

/// The platform a backend runs on (`apple`, `android`, `windows`, `linux`, `test`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PlatformDto {
    Windows,
    Android,
    Apple,
    Linux,
    Test,
}

impl From<Platform> for PlatformDto {
    fn from(value: Platform) -> Self {
        match value {
            Platform::Windows => Self::Windows,
            Platform::Android => Self::Android,
            Platform::Apple => Self::Apple,
            Platform::Linux => Self::Linux,
            Platform::Test => Self::Test,
        }
    }
}

impl std::fmt::Display for PlatformDto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Windows => "windows",
            Self::Android => "android",
            Self::Apple => "apple",
            Self::Linux => "linux",
            Self::Test => "test",
        })
    }
}

/// The radio's power state, as the platform reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AdapterStateDto {
    Unknown,
    Unavailable,
    PoweredOff,
    PoweredOn,
}

impl From<AdapterState> for AdapterStateDto {
    fn from(value: AdapterState) -> Self {
        match value {
            AdapterState::Unknown => Self::Unknown,
            AdapterState::Unavailable => Self::Unavailable,
            AdapterState::PoweredOff => Self::PoweredOff,
            AdapterState::PoweredOn => Self::PoweredOn,
        }
    }
}

impl std::fmt::Display for AdapterStateDto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Unknown => "unknown",
            Self::Unavailable => "unavailable",
            Self::PoweredOff => "powered_off",
            Self::PoweredOn => "powered_on",
        })
    }
}

/// What the platform lets this app do with its radio.
///
/// Split per capability because they are granted separately on Apple platforms: an app may scan
/// and not connect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AuthorizationStateDto {
    NotRequired,
    NotDetermined,
    Denied,
    Restricted,
    Authorized,
}

impl From<AuthorizationState> for AuthorizationStateDto {
    fn from(value: AuthorizationState) -> Self {
        match value {
            AuthorizationState::NotRequired => Self::NotRequired,
            AuthorizationState::NotDetermined => Self::NotDetermined,
            AuthorizationState::Denied => Self::Denied,
            AuthorizationState::Restricted => Self::Restricted,
            AuthorizationState::Authorized => Self::Authorized,
        }
    }
}

impl std::fmt::Display for AuthorizationStateDto {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::NotRequired => "not_required",
            Self::NotDetermined => "not_determined",
            Self::Denied => "denied",
            Self::Restricted => "restricted",
            Self::Authorized => "authorized",
        })
    }
}

/// What the platform itself reported about one failure.
///
/// The wire mirror of `blehub::PlatformErrorDetails`: numeric platform status and ATT codes are
/// diagnostics, never control flow, so a caller keeps branching on the failure's `code`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PlatformDetailsDto {
    pub platform: PlatformDto,
    pub code: Option<String>,
    pub name: Option<String>,
    pub message: Option<String>,
    pub status: Option<i32>,
    pub att_code: Option<i32>,
}

impl From<&PlatformErrorDetails> for PlatformDetailsDto {
    /// Destructured on purpose: a new contract field must be answered here, not silently dropped
    /// from the diagnostics a client can print.
    fn from(details: &PlatformErrorDetails) -> Self {
        let PlatformErrorDetails {
            platform,
            code,
            name,
            message,
            status,
            att_code,
        } = details;
        Self {
            platform: PlatformDto::from(*platform),
            code: code.clone(),
            name: name.clone(),
            message: message.clone(),
            status: *status,
            att_code: *att_code,
        }
    }
}

/// Which adoption request produced a `peripheral_adopted` receipt.
///
/// The two requests are different facts: `adopt_peripheral` is local (the client already held the
/// key), while `adopt_platform` is the backend's answer about native state. The frame carries the
/// distinction so no client has to infer it from the order requests were sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AdoptSourceDto {
    /// `adopt_peripheral`: the client named an owner-scoped key it already had.
    Key,
    /// `adopt_platform`: the backend resolved a platform identity to a key.
    Platform,
}

/// One inventory record. `key` is the backend's own opaque, owner-scoped id; `platform_id` is the
/// platform's own identity for the same peer when it exposes one (matching hint, never an address
/// to parse or log).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DeviceDto {
    pub key: String,
    pub platform_id: Option<String>,
    pub local_name: Option<String>,
    pub connected: bool,
    pub bonded: bool,
}

impl From<&DeviceRecord> for DeviceDto {
    /// Destructured on purpose: a new contract field must be answered here, not silently
    /// dropped from the inventory the wire reports.
    fn from(record: &DeviceRecord) -> Self {
        let DeviceRecord {
            key,
            platform_id,
            local_name,
            connected,
            bonded,
        } = record;
        Self {
            key: key.clone(),
            platform_id: platform_id.clone(),
            local_name: local_name.clone(),
            connected: *connected,
            bonded: *bonded,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct GattServiceDto {
    pub id: String,
    pub uuid: String,
    pub primary: bool,
    pub characteristics: Vec<GattCharacteristicDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct GattCharacteristicDto {
    pub id: String,
    pub uuid: String,
    pub properties: PropertiesDto,
    pub descriptors: Vec<GattDescriptorDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct GattDescriptorDto {
    pub id: String,
    pub uuid: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PropertiesDto {
    pub readable: bool,
    pub writable_with_response: bool,
    pub writable_without_response: bool,
    pub notifiable: bool,
    pub indicatable: bool,
}

/// Serializes one protocol value as text (the WebSocket carrier sends exactly
/// this for server frames).
pub fn to_json<T: Serialize + ?Sized>(value: &T) -> String {
    // Every frame is strings, integers and byte arrays: no map with non-string keys, no
    // non-finite float, nothing a serializer can refuse. A `Result` here would push an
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

/// Projects the contract's topology into the wire shape.
///
/// Every level **destructures** its source instead of reading fields off it: a field added to
/// `GattService`, `GattCharacteristic`, `GattDescriptor` or `CharacteristicProperties` fails this
/// function, so "does the wire carry it?" is a decision somebody makes rather than an omission
/// nobody notices. The alternative — giving the contract types serde — would freeze the wire's
/// id spelling (`u64` → decimal string) and enum labels into the BLE ABI, which is why the
/// projection exists at all.
pub fn project_gatt(database: &GattDatabase) -> Vec<GattServiceDto> {
    database
        .services
        .iter()
        .map(|service| {
            let GattService {
                id,
                uuid,
                primary,
                characteristics,
            } = service;
            GattServiceDto {
                id: id.value.to_string(),
                uuid: uuid.value.clone(),
                primary: *primary,
                characteristics: characteristics
                    .iter()
                    .map(|characteristic| {
                        let GattCharacteristic {
                            id,
                            uuid,
                            properties,
                            descriptors,
                        } = characteristic;
                        let CharacteristicProperties {
                            readable,
                            writable_with_response,
                            writable_without_response,
                            notifiable,
                            indicatable,
                        } = properties;
                        GattCharacteristicDto {
                            id: id.value.to_string(),
                            uuid: uuid.value.clone(),
                            properties: PropertiesDto {
                                readable: *readable,
                                writable_with_response: *writable_with_response,
                                writable_without_response: *writable_without_response,
                                notifiable: *notifiable,
                                indicatable: *indicatable,
                            },
                            descriptors: descriptors
                                .iter()
                                .map(|descriptor| {
                                    let GattDescriptor { id, uuid } = descriptor;
                                    GattDescriptorDto {
                                        id: id.value.to_string(),
                                        uuid: uuid.value.clone(),
                                    }
                                })
                                .collect(),
                        }
                    })
                    .collect(),
            }
        })
        .collect()
}

pub fn base64_encode(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    STANDARD.decode(text).ok()
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "export_tests.rs"]
mod export_tests;
