//! The serializable views a command returns and a channel carries.
//!
//! Every field is camelCase, the same spelling the daemon wire schema (`bleng-wire`) emits,
//! and the records themselves — `AdapterSnapshot`, `DeviceRecord`, `GattService`, `BondState`, the
//! two reason enums, `CancelOutcome` — come directly from `bleng-core`, not copies. What this module adds are the *command answers*: an envelope with
//! only the fields a command's own submission already fixes (a connect knows its connection; a
//! discovery knows its session), which the daemon's frames cannot supply without their carrier
//! fields. Ids the backend allocated are strings, for the same reason the wire uses strings: they
//! are opaque handles, not arithmetic. The two counters this window owns — `operation` and
//! `adapterVersion` — stay numbers, because they are local ordinals rather than handles to anything
//! native.
//!
//! A view is the *answer*, not the acceptance: every command here resolves only after the host's
//! own operation terminal, so a promise that resolves is a BLE fact.

use std::collections::BTreeMap;

use bleng::NotificationSubscription;
use bleng::lanes::{ConnectionEnd, ScanEvent};
use bleng_core::{
    AdapterSnapshot, AuthorizationState, BluetoothUuid, BondState, CancelOutcome,
    ConnectionEndReason, ConnectionId, DeviceRecord, FailureDomain, GattDatabase, GattService,
    MtuInfo, NotificationEndReason, NotificationMode, OperationFailure, PeripheralId, PhyInfo,
    Platform, ScanSessionId, ScanState, ScanStopReason, ScanStopResult, base64_encode,
};
use serde::Serialize;
use serde_json::Value;

/// The radio permission, in the vocabulary `initialize` reports for the adapter.
///
/// One field, one enum: `authorized` / `denied` / `notDetermined` (Apple can also answer
/// `notRequired` or `restricted`). `notDetermined` means asking shows a dialog; `denied` means it
/// will not.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionsView {
    pub state: AuthorizationState,
}

/// One live link.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionView {
    pub connection: String,
}

/// One open subscription: its id and the mode the platform actually enabled.
///
/// The same shape is a `status` row and the `wait_subscription_enabled` answer, so a window has one
/// type for one fact instead of two identical ones.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionView {
    pub subscription: String,
    pub actual_mode: Option<NotificationMode>,
}

/// What `initialize`/`status` report: the live owner as this window knows it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartView {
    /// The backend's platform (`apple`, `android`, …), as the capabilities report it.
    pub platform: Platform,
    /// The BLE contract revision the assembled backend was built against; the daemon's `hello`
    /// carries the same number, and assembly refuses a backend that does not match.
    pub contract_version: u32,
    /// The same struct the `adapter` frame carries: one snapshot, one shape.
    pub adapter: AdapterSnapshot,
    /// The version this snapshot was observed at. Pass it to `adapter_next` to wait for a change.
    pub adapter_version: u64,
    /// A scan is one value, not two: `active` carries the session, so "is scanning" and "which
    /// session" cannot disagree (they would if they were two reads, and the wire already models it
    /// this way).
    pub scan: ScanState,
    pub connections: Vec<ConnectionView>,
    pub subscriptions: Vec<SubscriptionView>,
}

/// One adapter snapshot, with the version that identifies it.
///
/// The adapter is a state, not a stream: a pull answers with the latest snapshot and its version,
/// so a caller can pass the version back to wait for the next change without a private queue.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterNextView {
    pub adapter: AdapterSnapshot,
    pub version: u64,
}

/// A submitted operation's handle: the id `wait_*` / `cancel_operation` take.
///
/// Every `begin_*` answers one, because every submission is interruptible between acceptance and
/// its terminal; only the acceptance itself is not an answer (a `wait_*` is).
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationView {
    pub operation: u64,
}

/// What `cancel` learned: the platform's typed answer. `requested` is the only label that means a
/// controller accepted the request — the terminal still follows, and cancelling never rolls
/// anything back. The other labels are answers, not failures. `CancelOutcome` is the client
/// protocol's type, so the wire, this window and React Native's JS surface use one vocabulary.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelView {
    pub outcome: CancelOutcome,
}

/// The scan lane's start receipt.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanStartedView {
    pub session: String,
}

/// Why a scan lane ended, in the window's vocabulary.
///
/// A closed set because a front end switches on it and the guest package already declares the same
/// three words. `ownerClosed` / `overflowed` are not scan-end facts on this surface: retirement and
/// a slow pull are a rejected pull, not a lane item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ScanEndReason {
    /// The window asked for the stop.
    Requested,
    /// The platform suspended scanning (Android).
    SystemSuspended,
    /// The scan ended with a BLE failure. See the item's `failure` for its code and diagnostics.
    Failed,
}

/// One manufacturer-data entry carried on an advertisement (base64 payload).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManufacturerDataView {
    pub company_id: u16,
    pub payload: String,
}

/// One service-data entry carried on an advertisement (base64 payload).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceDataView {
    pub service_uuid: BluetoothUuid,
    pub payload: String,
}

/// One item on a scan lane.
#[derive(Clone, Debug, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ScanEventView {
    Advertisement {
        peripheral: String,
        rssi: Option<i16>,
        name: Option<String>,
        /// The contract's UUID type: it serializes as its canonical text, so the window gets the
        /// same `string[]` the wire spells without a second copy of the shape.
        services: Vec<BluetoothUuid>,
        manufacturer_data: Vec<ManufacturerDataView>,
        service_data: Vec<ServiceDataView>,
        connectable: Option<bool>,
    },
    Ended {
        session: String,
        reason: ScanEndReason,
        #[serde(skip_serializing_if = "Option::is_none")]
        failure: Option<OperationFailure>,
        /// Display-only alias of `failure.message` for existing consumers.
        error: Option<String>,
    },
}

/// One lane item, or the event back when it is not an item.
///
/// `Started` is the `begin_scan` receipt, which the host documents as not appearing on the cursor;
/// it is answered with itself rather than as an item. A delivery failure is a rejected pull, not an
/// event.
impl TryFrom<ScanEvent> for ScanEventView {
    type Error = ScanEvent;

    fn try_from(event: ScanEvent) -> Result<Self, Self::Error> {
        Ok(match event {
            started @ ScanEvent::Started { .. } => return Err(started),
            ScanEvent::Advertisement { advertisement } => Self::Advertisement {
                peripheral: advertisement.peripheral_id.value.to_string(),
                rssi: advertisement.rssi,
                name: advertisement.local_name,
                services: advertisement.advertised_services,
                manufacturer_data: advertisement
                    .manufacturer_data
                    .into_iter()
                    .map(|item| ManufacturerDataView {
                        company_id: item.company_id,
                        payload: base64_encode(&item.payload),
                    })
                    .collect(),
                service_data: advertisement
                    .service_data
                    .into_iter()
                    .map(|item| ServiceDataView {
                        service_uuid: item.service_uuid,
                        payload: base64_encode(&item.payload),
                    })
                    .collect(),
                connectable: advertisement.connectable,
            },
            ScanEvent::Stopped { scan_id, result } => {
                let (reason, failure) = match result {
                    ScanStopResult::Ok { reason } => (
                        match reason {
                            ScanStopReason::Requested { .. } => ScanEndReason::Requested,
                            ScanStopReason::SystemSuspended => ScanEndReason::SystemSuspended,
                        },
                        None,
                    ),
                    ScanStopResult::Err { error } => (
                        ScanEndReason::Failed,
                        Some(bleng::failure::ble_failure(
                            FailureDomain::Operation,
                            "ble",
                            error,
                        )),
                    ),
                };
                Self::Ended {
                    session: scan_id.value.to_string(),
                    reason,
                    error: failure.as_ref().map(|failure| failure.message.clone()),
                    failure,
                }
            }
        })
    }
}

/// One item on a subscription lane.
#[derive(Clone, Debug, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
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
        reason: NotificationEndReason,
    },
}

/// The topology one discovery produced. The session id is new on every discovery (and after a
/// cache refresh), so a front end must not reuse characteristics across sessions.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GattView {
    pub session: String,
    pub services: Vec<GattService>,
}

/// One characteristic read, carried as base64 text (the wire's spelling for bytes).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ValueView {
    pub value: String,
}

/// A platform bond receipt.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BondView {
    pub state: BondState,
}

/// How one link ended, as this window observed it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionEndedView {
    pub connection: String,
    pub reason: ConnectionEndReason,
    /// The platform's own words for the end, when it gave any.
    pub message: Option<String>,
    /// The structured failure projected through `bleng::failure`, when the end carried an error.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<OperationFailure>,
}

impl ConnectionEndedView {
    pub(crate) fn new(connection: ConnectionId, end: ConnectionEnd) -> Self {
        let message = end.error.as_ref().map(|error| error.message.clone());
        let failure = end
            .error
            .map(|error| bleng::failure::ble_failure(FailureDomain::Operation, "ble", error));
        Self {
            connection: connection.to_string(),
            reason: end.reason,
            message,
            failure,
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
/// Branch on `kind`: `state` carries the platform-reported `BondState` (with `ended: true` on the
/// final transition); `ended` marks the retained end of the progress lane. A step is observation,
/// never the receipt: the receipt is the bond's own `wait`.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BondProgressView {
    State { state: BondState, ended: bool },
    Ended,
}

/// One adopted inventory key.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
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

    /// The consuming conversion: the submission's own answer, shaped for this window.
    fn into_view(self) -> Self::View;

    fn project(self) -> Result<Value, serde_json::Error> {
        serde_json::to_value(self.into_view())
    }
}

/// The empty receipt: a write, a priority request, a stop.
impl Project for () {
    type View = ();

    fn into_view(self) {}
}

/// Characteristic and descriptor reads: bytes, which the wire carries as base64.
impl Project for Vec<u8> {
    type View = ValueView;

    fn into_view(self) -> ValueView {
        ValueView {
            value: base64_encode(&self),
        }
    }
}

impl Project for GattDatabase {
    type View = GattView;

    fn into_view(self) -> GattView {
        GattView {
            session: self.gatt_session_id.value.to_string(),
            services: self.services,
        }
    }
}

impl Project for i16 {
    type View = i16;

    fn into_view(self) -> i16 {
        self
    }
}

impl Project for MtuInfo {
    type View = MtuInfo;

    fn into_view(self) -> MtuInfo {
        self
    }
}

impl Project for PhyInfo {
    type View = PhyInfo;

    fn into_view(self) -> PhyInfo {
        self
    }
}

impl Project for BondState {
    type View = BondView;

    fn into_view(self) -> BondView {
        BondView { state: self }
    }
}

impl Project for Vec<DeviceRecord> {
    type View = Vec<DeviceRecord>;

    fn into_view(self) -> Vec<DeviceRecord> {
        self
    }
}

impl Project for PeripheralId {
    type View = PeripheralView;

    fn into_view(self) -> PeripheralView {
        PeripheralView {
            peripheral: self.value.to_string(),
        }
    }
}

/// Every operation output must name its window shape, because `Pending` is implemented once for
/// every `PendingCommand`. The lane-bound answers use these projections too: `wait_connect`,
/// `wait_scan_started` and `wait_subscription_enabled` return the projection instead of rebuilding
/// the same envelope by hand, and `SubscriptionView` additionally backs `status`.
impl Project for ConnectionId {
    type View = ConnectionView;

    fn into_view(self) -> ConnectionView {
        ConnectionView {
            connection: self.value.to_string(),
        }
    }
}

impl Project for ScanSessionId {
    type View = ScanStartedView;

    fn into_view(self) -> ScanStartedView {
        ScanStartedView {
            session: self.value.to_string(),
        }
    }
}

impl Project for NotificationSubscription {
    type View = SubscriptionView;

    fn into_view(self) -> SubscriptionView {
        SubscriptionView {
            subscription: self.subscription.value.to_string(),
            actual_mode: self.actual_mode,
        }
    }
}
