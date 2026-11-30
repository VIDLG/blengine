//! The serializable views a command returns and a channel carries.
//!
//! Field names are snake_case and match the client protocol schema (`bleng-protocol`), so a front end reads one
//! vocabulary whether the answer arrives as a command result, a `Channel` item, or a global event.
//! Ids are strings for the same reason the wire uses strings: they are opaque handles, not
//! arithmetic.
//!
//! A view is the *answer*, not the acceptance: every command here resolves only after the host's
//! own operation terminal, so a promise that resolves is a BLE fact.

use std::collections::BTreeMap;

use bleng_host::{
    BleEventError, BondState, CancelOutcome, ConnectionEnd, DeviceRecord, GattDatabase, MtuInfo,
    NotificationMode, NotificationSubscription, ScanEvent, ScanStopReason, ScanStopResult,
};
use bleng_protocol::{
    AdapterDto, BondStateDto, ConnectionEndByDto, DeviceDto, GattServiceDto,
    NotificationEndReasonDto, NotificationModeStateDto, PlatformDto, project_gatt,
};
use serde::Serialize;
use serde_json::Value;

/// One live link.
#[derive(Clone, Debug, Serialize)]
pub struct ConnectionView {
    pub connection: String,
}

/// One open subscription.
#[derive(Clone, Debug, Serialize)]
pub struct SubscriptionView {
    pub subscription: String,
    pub actual_mode: Option<NotificationModeStateDto>,
}

/// What `initialize`/`status` report: the live owner as this window knows it.
#[derive(Clone, Debug, Serialize)]
pub struct StartView {
    /// The backend's platform (`apple`, `android`, …), as the capabilities report it.
    pub platform: PlatformDto,
    pub contract_version: u32,
    /// The same struct the `adapter` frame carries: one snapshot, one shape.
    pub adapter: AdapterDto,
    /// The version this snapshot was observed at. Pass it to `adapter_next` to wait for a change.
    pub adapter_version: u64,
    pub scanning: bool,
    /// The session the live scan owns, so a front end can name it without a second call.
    pub scan_session: Option<String>,
    pub connections: Vec<ConnectionView>,
    pub subscriptions: Vec<SubscriptionView>,
}

/// One adapter snapshot, with the version that identifies it.
///
/// The adapter is a state, not a stream: a pull answers with the latest snapshot and its version,
/// so a caller can pass the version back to wait for the next change without a private queue.
#[derive(Clone, Debug, Serialize)]
pub struct AdapterNextView {
    pub adapter: AdapterDto,
    pub version: u64,
}

/// A capability the webview can `wait`/`cancel`. Only operations that must be interruptible
/// return one; everything that settles immediately is a plain command result.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct OperationView {
    pub operation: u64,
}

/// What `cancel` learned: the platform's typed answer. `requested` is the only label that means a
/// controller accepted the request — the terminal still follows, and cancelling never rolls
/// anything back. The other labels are answers, not failures.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct CancelView {
    pub outcome: &'static str,
}

impl CancelView {
    pub(crate) fn new(outcome: CancelOutcome) -> Self {
        Self {
            outcome: outcome.label(),
        }
    }
}

/// The scan lane's start receipt.
#[derive(Clone, Debug, Serialize)]
pub struct ScanStartedView {
    pub session: String,
}

/// One item on a scan lane.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScanEventView {
    Advertisement {
        peripheral: String,
        rssi: Option<i16>,
        name: Option<String>,
        services: Vec<String>,
    },
    Ended {
        session: String,
        reason: String,
        error: Option<String>,
    },
}

impl ScanEventView {
    /// One lane item, or `None` for the lane's confirmed start — that fact is the `begin_scan`
    /// result, and the host documents it as not appearing here. A delivery failure is a rejected
    /// pull, not an item.
    pub(crate) fn from_event(event: ScanEvent) -> Option<Self> {
        Some(match event {
            ScanEvent::Started { .. } => return None,
            ScanEvent::Advertisement { advertisement } => Self::Advertisement {
                peripheral: advertisement.peripheral_id.value.to_string(),
                rssi: advertisement.rssi,
                name: advertisement.local_name,
                services: advertisement
                    .advertised_services
                    .into_iter()
                    .map(|uuid| uuid.value)
                    .collect(),
            },
            ScanEvent::Stopped { scan_id, result } => {
                let (reason, error) = stop_reason(&result);
                Self::Ended {
                    session: scan_id.value.to_string(),
                    reason: reason.to_owned(),
                    error,
                }
            }
        })
    }
}

fn stop_reason(result: &ScanStopResult) -> (&'static str, Option<String>) {
    match result {
        ScanStopResult::Ok { reason } => (
            match reason {
                ScanStopReason::Requested { .. } => "requested",
                ScanStopReason::SystemSuspended => "system_suspended",
            },
            None,
        ),
        ScanStopResult::Err { error } => ("failed", Some(error.message.clone())),
    }
}

/// One item on a subscription lane.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NotificationView {
    Value {
        connection: String,
        session: String,
        subscription: String,
        characteristic: String,
        /// Base64, exactly as the BLE contract carries bytes.
        value: String,
    },
    Ended {
        connection: String,
        session: String,
        subscription: String,
        reason: NotificationEndReasonDto,
    },
}

/// Link facts from `query_mtu`/`request_mtu`.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct MtuView {
    pub mtu: Option<u16>,
    pub maximum_write_with_response: Option<u16>,
    pub maximum_write_without_response: Option<u16>,
}

impl From<MtuInfo> for MtuView {
    fn from(info: MtuInfo) -> Self {
        let MtuInfo {
            mtu,
            maximum_write_with_response,
            maximum_write_without_response,
        } = info;
        Self {
            mtu,
            maximum_write_with_response,
            maximum_write_without_response,
        }
    }
}

/// The topology one discovery produced. The session id is new on every discovery (and after a
/// cache refresh), so a front end must not reuse characteristics across sessions.
#[derive(Clone, Debug, Serialize)]
pub struct GattView {
    pub session: String,
    pub services: Vec<GattServiceDto>,
}

/// One characteristic read, as bytes.
#[derive(Clone, Debug, Serialize)]
pub struct ValueView {
    pub value: String,
}

/// A platform bond receipt.
#[derive(Clone, Debug, Serialize)]
pub struct BondView {
    pub state: BondStateDto,
}

/// The subscription `subscribe` opened.
#[derive(Clone, Debug, Serialize)]
pub struct SubscribedView {
    pub subscription: String,
    pub actual_mode: Option<NotificationModeStateDto>,
}

/// How one link ended, as this window observed it.
#[derive(Clone, Debug, Serialize)]
pub struct ConnectionEndedView {
    pub connection: String,
    pub by: ConnectionEndByDto,
    pub error: Option<String>,
}

impl ConnectionEndedView {
    pub(crate) fn new(connection: u64, end: ConnectionEnd) -> Self {
        Self {
            connection: connection.to_string(),
            by: bleng_host::connection_end_by(end.by),
            error: end.error.map(|error: BleEventError| error.message),
        }
    }
}

/// What `shutdown` proved: the native resources the owner retired, by name.
///
/// Every value must be zero for the exit to count as resource-zero; the map is the evidence,
/// not a formality.
pub type ShutdownView = BTreeMap<String, u64>;

/// One bond progress step, pulled with `bond_next`.
///
/// `state` is what the platform reported; `ended` is true only on the terminal state. A step is
/// observation, never the receipt: the receipt is the bond's own `wait`.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct BondStateView {
    pub state: BondStateDto,
    pub ended: bool,
}

/// One companion-presence transition.
///
/// `present` never means connected: presence is an association fact. `key` is the same
/// owner-scoped inventory key `begin_device_query` returns, so `adopt_peripheral` is still how a
/// caller obtains a connectable capability.
#[derive(Clone, Debug, Serialize)]
pub struct CompanionPresenceView {
    pub present: bool,
    pub key: String,
    pub local_name: Option<String>,
}

impl From<bleng_host::CompanionPresence> for CompanionPresenceView {
    fn from(presence: bleng_host::CompanionPresence) -> Self {
        Self {
            present: presence.present,
            key: presence.key,
            local_name: presence.local_name,
        }
    }
}

/// One adopted inventory key.
#[derive(Clone, Debug, Serialize)]
pub struct PeripheralView {
    pub peripheral: String,
}

/// What one submission's terminal is worth, as JSON for the window.
///
/// The submission fixed the concrete operation, so the projection is decided at the call site that
/// knew the type (`begin_read_characteristic` yields `ValueView`, `begin_query_devices` yields
/// records). This trait is only the erasure at the IPC boundary, where every answer is serialized
/// anyway — a front end still reads one typed view per verb.
pub(crate) trait Project: Sized {
    type View: Serialize;

    fn view(self) -> Self::View;

    fn project(self) -> Result<Value, serde_json::Error> {
        serde_json::to_value(self.view())
    }
}

/// The empty receipt: a write, a priority request, a stop.
impl Project for () {
    type View = ();

    fn view(self) {}
}

/// Characteristic and descriptor reads: bytes, which the wire carries as base64.
impl Project for Vec<u8> {
    type View = ValueView;

    fn view(self) -> ValueView {
        ValueView {
            value: bleng_protocol::base64_encode(&self),
        }
    }
}

impl Project for GattDatabase {
    type View = GattView;

    fn view(self) -> GattView {
        GattView {
            session: self.gatt_session_id.value.to_string(),
            services: project_gatt(&self),
        }
    }
}

impl Project for i16 {
    type View = i16;

    fn view(self) -> i16 {
        self
    }
}

impl Project for MtuInfo {
    type View = MtuView;

    fn view(self) -> MtuView {
        self.into()
    }
}

impl Project for BondState {
    type View = BondView;

    fn view(self) -> BondView {
        BondView { state: self.into() }
    }
}

impl Project for Vec<DeviceRecord> {
    type View = Vec<DeviceDto>;

    fn view(self) -> Vec<DeviceDto> {
        self.iter().map(DeviceDto::from).collect()
    }
}

impl Project for bleng_host::PeripheralId {
    type View = PeripheralView;

    fn view(self) -> PeripheralView {
        PeripheralView {
            peripheral: self.value.to_string(),
        }
    }
}

/// The lane-bound submissions project their own answer too, so the erased wait has no special
/// case. A window reaches them through `wait_connect` / `wait_scan_started` /
/// `wait_subscription_enabled`, which also bind the lane that answer came with.
impl Project for bleng_host::ConnectionId {
    type View = ConnectionView;

    fn view(self) -> ConnectionView {
        ConnectionView {
            connection: self.value.to_string(),
        }
    }
}

impl Project for bleng_host::ScanSessionId {
    type View = ScanStartedView;

    fn view(self) -> ScanStartedView {
        ScanStartedView {
            session: self.value.to_string(),
        }
    }
}

impl Project for NotificationSubscription {
    type View = SubscribedView;

    fn view(self) -> SubscribedView {
        self.into()
    }
}

/// A platform-reported notification mode, as the wire spells it.
pub(crate) fn resolve_mode(mode: NotificationMode) -> NotificationModeStateDto {
    mode.into()
}

impl From<NotificationSubscription> for SubscribedView {
    fn from(subscription: NotificationSubscription) -> Self {
        Self {
            subscription: subscription.subscription.value.to_string(),
            actual_mode: subscription.actual_mode.map(resolve_mode),
        }
    }
}
