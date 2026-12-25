use super::{BluetoothUuid, CommandDispatchError, OperationFailure};

/// Bluetooth local names are limited to 248 UTF-8 bytes, so a longer name filter (or the association
/// label shown in a platform chooser) cannot match anything.
pub const MAX_LOCAL_NAME_BYTES: usize = 248;

/// Per-link admission budget for active and queued I/O, including subscription transitions.
/// Discovery and connection lifecycle commands have separate admission rules.
pub const MAX_PENDING_IO_PER_CONNECTION: usize = 1_024;

/// Largest caller operation or observation wait, in milliseconds.
pub const MAX_OPERATION_TIMEOUT_MS: u64 = 86_400_000;

/// Default number of items pulled per framework batch.
pub const DEFAULT_BATCH_LIMIT: u32 = 64;
/// Maximum number of items crossing a framework boundary in one pull.
pub const MAX_BATCH_LIMIT: u32 = 256;

/// ATT limits an attribute value to 512 octets; a platform's per-write limit may be lower.
pub const MAX_WRITE_VALUE_BYTES: usize = 512;

/// Largest delay the scan DTO can represent. Android's `setReportDelay(long)` accepts the full range.
pub const MAX_SCAN_REPORT_DELAY_MS: u32 = u32::MAX;

/// Bounds for the platform identity a caller may submit (`adopt_platform`).
///
/// Apple's identifier is a 36-character UUID and Android's address is 17 bytes, so this is a
/// generous ceiling that still refuses an unbounded string before it reaches a backend.
pub const MAX_PLATFORM_ID_BYTES: usize = 128;

/// Minimum and maximum MTU values accepted by the canonical contract.
pub const MIN_MTU: u16 = 23;
pub const MAX_MTU: u16 = 517;

/// Validates an operation or observation timeout in milliseconds against the canonical contract.
pub fn validate_timeout_ms(timeout_ms: u64, subject: &str) -> Result<u64, Box<OperationFailure>> {
    if !(1..=MAX_OPERATION_TIMEOUT_MS).contains(&timeout_ms) {
        return Err(Box::new(OperationFailure::input(
            "invalid_timeout",
            format!("{subject} must be an integer between 1 ms and 24 hours"),
        )));
    }
    Ok(timeout_ms)
}

/// Validates a requested ATT MTU against [`MIN_MTU`]`..=`[`MAX_MTU`].
pub fn validate_mtu(mtu: u16) -> Result<u16, Box<OperationFailure>> {
    if !(MIN_MTU..=MAX_MTU).contains(&mtu) {
        return Err(Box::new(OperationFailure::input(
            "invalid_mtu",
            format!("mtu must be an integer between {MIN_MTU} and {MAX_MTU}"),
        )));
    }
    Ok(mtu)
}

/// Validates that a requested PHY preference enables at least one TX PHY and at least one RX PHY.
pub fn validate_phy_preference(preference: &PhyPreference) -> Result<(), Box<OperationFailure>> {
    if preference.tx.is_empty() {
        return Err(Box::new(OperationFailure::input(
            "invalid_phy",
            "tx phy mask must enable at least one PHY",
        )));
    }
    if preference.rx.is_empty() {
        return Err(Box::new(OperationFailure::input(
            "invalid_phy",
            "rx phy mask must enable at least one PHY",
        )));
    }
    Ok(())
}

/// A caller-supplied advertisement filter is bounded so no filter can be unbounded. The number
/// mirrors the wire guard on a write value; it is an input bound, not a claim about what an
/// advertisement carries.
const MAX_MANUFACTURER_DATA_FILTER_BYTES: usize = MAX_WRITE_VALUE_BYTES;

/// Search-mode hint for Android's LE scanner. Apple rejects a scan that sets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum AndroidScanMode {
    /// Lowest power; scan windows are sparse.
    LowPower,
    /// Balance of latency and power.
    Balanced,
    /// Highest duty cycle; lowest latency and highest power.
    LowLatency,
    /// Opportunistic scans that do not affect other scanners.
    Opportunistic,
}

/// Preferred PHY for Android's LE scanner. Requires API 26; Apple rejects it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum AndroidScanPhy {
    Le1m,
    Le2m,
    LeCoded,
}

/// Android-only native scan tuning.
///
/// These are scanner hints, not part of the engine's fixed match predicate: they change how the
/// platform scans, never what counts as a match. Apple has no equivalent and rejects any scan that
/// sets this record, instead of silently scanning with different behaviour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AndroidScanOptions {
    pub scan_mode: Option<AndroidScanMode>,
    pub phy: Option<AndroidScanPhy>,
    /// Scanner batch delay in milliseconds; `0` reports every result immediately.
    pub report_delay_ms: Option<u32>,
    /// Scan only legacy (non-extended) advertisements.
    pub legacy: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[strum(serialize_all = "camelCase")]
pub enum WriteType {
    WithResponse,
    WithoutResponse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[strum(serialize_all = "camelCase")]
pub enum NotificationMode {
    Notification,
    Indication,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[strum(serialize_all = "camelCase")]
pub enum NotificationModeRequest {
    PlatformDefault,
    /// A *request* to use notifications; the wire spells the mode, not the requirement.
    #[cfg_attr(feature = "wire", serde(rename = "notification"))]
    #[strum(serialize = "notification")]
    RequireNotification,
    /// A *request* to use indications; the wire spells the mode, not the requirement.
    #[cfg_attr(feature = "wire", serde(rename = "indication"))]
    #[strum(serialize = "indication")]
    RequireIndication,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotificationAction {
    Enable { mode: NotificationModeRequest },
    Disable,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ScanOptions {
    pub service_uuids: Vec<BluetoothUuid>,
    pub name_prefix: Option<String>,
    /// Require an exact local-name match. Applied on both platforms by the scan predicate.
    pub exact_name: Option<String>,
    pub company_id: Option<u16>,
    /// Require an advertisement RSSI at or above this value. Absent RSSI never matches.
    pub min_rssi: Option<i16>,
    /// Require a manufacturer-data payload match (prefix, or masked equality when `mask` is set).
    pub manufacturer_data: Option<ManufacturerDataFilter>,
    /// Android-only scanner tuning; `None` keeps the engine's fixed defaults. Apple rejects it.
    pub android: Option<AndroidScanOptions>,
    pub allow_duplicates: bool,
}

/// One manufacturer-data predicate: the payload must start with `data`, or match it byte-for-byte
/// under `mask` when a mask is supplied. An entry with a different `company_id` never matches.
///
/// The filter's own size is bounded by the same wire guard as a write value, so a caller cannot
/// submit an unbounded mask; `mask` must be exactly as long as `data`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct ManufacturerDataFilter {
    pub company_id: u16,
    pub data: Vec<u8>,
    pub mask: Option<Vec<u8>>,
}

impl ManufacturerDataFilter {
    fn validate(&self) -> Result<(), CommandDispatchError> {
        if self.data.len() > MAX_MANUFACTURER_DATA_FILTER_BYTES {
            return Err(CommandDispatchError::InvalidRequest {
                detail: format!(
                    "manufacturer_data.data exceeds {MAX_MANUFACTURER_DATA_FILTER_BYTES} bytes"
                ),
            });
        }
        if let Some(mask) = &self.mask
            && mask.len() != self.data.len()
        {
            return Err(CommandDispatchError::InvalidRequest {
                detail: "manufacturer_data.mask must match data length".to_owned(),
            });
        }
        Ok(())
    }
}

/// Maximum number of service UUID filters accepted in a single command.
/// Keeps cross-platform scan/inventory filter allocations and Android Binder IPC bounded.
pub const MAX_SERVICE_UUIDS: usize = 256;

/// Canonicalizes one command's UUID list in place, naming the offending index.
///
/// Every command that carries service UUIDs shares this rule, so a caller cannot get a different
/// accepted spelling depending on which command it submitted.
pub(crate) fn canonicalize_service_uuids(
    uuids: &mut [BluetoothUuid],
) -> Result<(), CommandDispatchError> {
    if uuids.len() > MAX_SERVICE_UUIDS {
        return Err(CommandDispatchError::InvalidRequest {
            detail: format!("service_uuids exceeds {MAX_SERVICE_UUIDS} entries"),
        });
    }
    for (index, service_uuid) in uuids.iter_mut().enumerate() {
        let Some(canonical) = BluetoothUuid::canonicalize(&service_uuid.value) else {
            return Err(CommandDispatchError::InvalidRequest {
                detail: format!("service_uuids[{index}] is not a valid Bluetooth UUID"),
            });
        };
        *service_uuid = canonical;
    }
    Ok(())
}

/// One caller-supplied name filter: non-empty and within the Bluetooth local-name limit.
pub(crate) fn validate_name_filter(field: &str, name: &str) -> Result<(), CommandDispatchError> {
    if name.is_empty() {
        return Err(CommandDispatchError::InvalidRequest {
            detail: format!("{field} must not be empty"),
        });
    }
    if name.len() > MAX_LOCAL_NAME_BYTES {
        return Err(CommandDispatchError::InvalidRequest {
            detail: format!("{field} exceeds {MAX_LOCAL_NAME_BYTES} UTF-8 bytes"),
        });
    }
    Ok(())
}

impl ScanOptions {
    /// The canonical scan-filter contract, and the rule every caller passes through.
    ///
    /// It is public so a foreign boundary can refuse an invalid filter **synchronously** — with the
    /// same message the engine would produce — instead of re-implementing the rules or letting a
    /// caller mistake surface only as a later dispatch rejection.
    pub fn validated(mut self) -> Result<Self, CommandDispatchError> {
        self.validate_and_canonicalize()?;
        Ok(self)
    }

    fn validate_and_canonicalize(&mut self) -> Result<(), CommandDispatchError> {
        canonicalize_service_uuids(&mut self.service_uuids)?;
        if let Some(name_prefix) = &self.name_prefix {
            validate_name_filter("name_prefix", name_prefix)?;
        }
        if let Some(exact_name) = &self.exact_name {
            validate_name_filter("exact_name", exact_name)?;
        }
        if let Some(filter) = &self.manufacturer_data {
            filter.validate()?;
        }

        Ok(())
    }
}

/// The typed answer to one cancellation request.
///
/// A cancellation is a *request*, so "already finished" and "nothing in flight" are answers about
/// the target, not failures; a real dispatch/ownership fault stays on the `Err` side of the same
/// call. Only [`CancelOutcome::Requested`] means a controller accepted the request, and the target's
/// own terminal still follows. The same vocabulary is used by the backend boundary, the runtime, the
/// product facades and the local wire, so no layer has to reclassify one answer as another's failure.
///
/// [`CancelOutcome::label`] returns `snake_case` for logs and CLI receipts (`already_terminal`),
/// while the `wire` / TypeScript JSON projection uses `camelCase` (`"alreadyTerminal"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, strum::IntoStaticStr)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[strum(serialize_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum CancelOutcome {
    /// The request reached the operation's controller; the terminal still follows.
    ///
    /// For the engine this settles the caller: its wait answers `Cancelled`, and the operation's
    /// own domain evidence is not published, even when the backend's terminal arrived just before
    /// this answer. A backend must therefore answer `Requested` only for work it has not already
    /// completed: once it has emitted a successful terminal for the command the answer is
    /// `AlreadyTerminal`, so a finished write is never reported to the caller as cancelled.
    Requested,
    /// The operation was already terminal; there was nothing to interrupt.
    AlreadyTerminal,
    /// No operation of this kind is in flight for this owner.
    NotInFlight,
    /// The operation exists but this capability cannot be cancelled.
    NotCancellable,
    /// The owner is closing; the request cannot be delivered.
    OwnerUnavailable,
}

impl CancelOutcome {
    /// Whether a controller accepted the request (the only case that answers `cancelled: true`).
    pub fn was_requested(self) -> bool {
        matches!(self, Self::Requested)
    }

    /// The stable `snake_case` label for logs and CLI receipts (`requested`, `already_terminal`, …).
    ///
    /// Pinned by the contract test beside this enum; JSON/TypeScript wire projection uses `camelCase`.
    pub fn label(self) -> &'static str {
        self.into()
    }
}

/// Which system device inventory to read.
///
/// A query is read-only and never creates a connectable capability: the returned keys are for
/// display and correlation, not native addressing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[strum(serialize_all = "camelCase")]
pub enum DeviceQueryKind {
    Connected,
    Bonded,
    /// Companion-device associations this app registered with the platform (Android API 26+).
    ///
    /// It is a system association list, not a link: an associated device may be absent, and the
    /// record reports neither `connected` nor `bonded`. Apple has no equivalent association model,
    /// so it refuses this kind with `not_supported`.
    Companion,
}

/// One read-only device in a system inventory.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct DeviceRecord {
    /// Opaque and owner-scoped. Comparable with `peripheral.key()` when the same peer was scanned,
    /// but it cannot address native state on its own.
    pub key: String,
    /// The platform's own durable identity for this peer, when the platform exposes one.
    ///
    /// Android reports the device address; Apple reports the `CBPeripheral` identifier. Opaque to
    /// callers: store it and compare it, never parse it, and never log it. `None` when the platform
    /// withholds an identity (a privacy address it will not reveal) or this backend has none.
    ///
    /// Not promised stable across platforms, OS versions or app reinstalls: it is a matching hint
    /// for the app's own storage, not a device-identity contract. Callers can pass it to
    /// `adopt_platform` to resolve a connectable peripheral handle without scanning.
    pub platform_id: Option<String>,
    pub local_name: Option<String>,
    pub connected: bool,
    pub bonded: bool,
}

/// Link-level MTU and payload limits reported by the platform.
///
/// `mtu` is absent when the platform does not expose the negotiated value (CoreBluetooth does not).
/// Payload limits are absent when the platform cannot report them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct MtuInfo {
    pub mtu: Option<u16>,
    pub maximum_write_with_response: Option<u16>,
    pub maximum_write_without_response: Option<u16>,
}

/// Active or preferred Bluetooth LE physical layer (PHY) modulation for a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[strum(serialize_all = "camelCase")]
pub enum BlePhy {
    /// 1 Msym/s uncoded PHY (baseline BLE 4.x/5.x).
    Le1m,
    /// 2 Msym/s uncoded PHY (BLE 5.0 high-throughput mode).
    Le2m,
    /// Long-range forward-error-corrected PHY (BLE 5.0 Coded PHY).
    LeCoded,
}

/// Coding scheme preference when LE Coded PHY is enabled in a [`PhyPreference`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, strum::Display)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[strum(serialize_all = "camelCase")]
pub enum CodedPhyOption {
    /// No coding preference between S=2 and S=8.
    #[default]
    NoPreferred,
    /// Prefer S=2 coding (500 kbps).
    S2,
    /// Prefer S=8 coding (125 kbps, longest range).
    S8,
}

/// Bit-free set of preferred PHYs for one link direction (TX or RX).
///
/// At least one PHY must be enabled when submitting a [`PhyPreference`]; an all-false mask is
/// refused by contract validation before reaching any backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct PhyMask {
    #[cfg_attr(feature = "wire", serde(default))]
    pub le1m: bool,
    #[cfg_attr(feature = "wire", serde(default))]
    pub le2m: bool,
    #[cfg_attr(feature = "wire", serde(default))]
    pub le_coded: bool,
}

impl PhyMask {
    pub const fn le_1m() -> Self {
        Self {
            le1m: true,
            le2m: false,
            le_coded: false,
        }
    }

    pub const fn le_2m() -> Self {
        Self {
            le1m: false,
            le2m: true,
            le_coded: false,
        }
    }

    pub const fn le_coded() -> Self {
        Self {
            le1m: false,
            le2m: false,
            le_coded: true,
        }
    }

    pub const fn all() -> Self {
        Self {
            le1m: true,
            le2m: true,
            le_coded: true,
        }
    }

    pub const fn is_empty(self) -> bool {
        !self.le1m && !self.le2m && !self.le_coded
    }
}

/// Caller's preferred TX/RX PHY set and LE Coded option for an active connection.
///
/// Platforms that do not expose connection PHY negotiation (CoreBluetooth manages LE 2M
/// automatically with no public API) reject the command with `CommandDispatchError::NotSupported`
/// rather than silently pretending the preference was applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct PhyPreference {
    pub tx: PhyMask,
    pub rx: PhyMask,
    #[cfg_attr(feature = "wire", serde(default))]
    pub coded_option: CodedPhyOption,
}

impl PhyPreference {
    pub const fn symmetric(mask: PhyMask) -> Self {
        Self {
            tx: mask,
            rx: mask,
            coded_option: CodedPhyOption::NoPreferred,
        }
    }

    pub const fn le_1m() -> Self {
        Self::symmetric(PhyMask::le_1m())
    }

    pub const fn le_2m() -> Self {
        Self::symmetric(PhyMask::le_2m())
    }

    pub const fn le_coded(coded_option: CodedPhyOption) -> Self {
        Self {
            tx: PhyMask::le_coded(),
            rx: PhyMask::le_coded(),
            coded_option,
        }
    }
}

/// Active TX and RX PHY reported by the platform for a connection.
///
/// This is the platform's snapshot from a query or negotiation callback, never an echo of the
/// caller's requested preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct PhyInfo {
    pub tx_phy: BlePhy,
    pub rx_phy: BlePhy,
}

/// Requested link scheduling preference. This is the caller's request, not a measured link mode.
///
/// Platforms that do not expose connection priority reject the command with
/// `CommandDispatchError::NotSupported` instead of silently ignoring it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[strum(serialize_all = "camelCase")]
pub enum ConnectionPriority {
    /// Throughput between the two peers; the platform's default scheduling.
    Balanced,
    /// Favour throughput over latency and power.
    High,
    /// Favour power over throughput.
    LowPower,
}

/// The platform-reported bond (pairing) state for one peer.
///
/// `Bonding` is progress, not a terminal; an app must keep waiting until `Bonded` or the operation
/// reports a failure. There is no cross-platform promise that a bond survives reinstall, and none
/// that a bonded peer reconnects without user interaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(rename_all = "camelCase"))]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[strum(serialize_all = "camelCase")]
pub enum BondState {
    None,
    Bonding,
    Bonded,
}
