//! One Android BLE link: its lifecycle phase, GATT discovery state, and connection callbacks.

use std::collections::HashMap;

use bleng_backend_kit::lane::{OperationLane, OrphanFence};
use bleng_backend_kit::timer::{TimerHandle, WatchdogSlot};
use bleng_core::{
    BleErrorCategory, BleEvent, BleEventError, CommandId, ConnectionId, ConnectionState,
    ConnectionStateResult, GattCharacteristicId, GattSessionId, PeripheralId, SubscriptionId,
};

use crate::io::{Io, NativeAction, NotificationPhase, queue_notification_cleanup};
use crate::mapper::gatt_status_error;
use crate::topology::{Topology, discover_topology};

/// Android's `BluetoothGatt.GATT_SUCCESS`.
pub(crate) const GATT_SUCCESS: i32 = 0;
/// Android's `BluetoothGatt.STATE_CONNECTED` / `STATE_DISCONNECTED`.
pub(crate) const STATE_CONNECTED: i32 = 2;
pub(crate) const STATE_DISCONNECTED: i32 = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkPhase {
    Connecting,
    Connected,
    /// A disconnect this backend asked for; the terminal is the framework's state change.
    Disconnecting {
        command: CommandId,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WatchdogKind {
    Disconnect,
    Discovery,
    Io,
}

/// Process-unique identity of one Java GATT client or one scan callback, including during start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ClientId(pub(crate) i64);

impl ClientId {
    pub(crate) fn allocate() -> Option<Self> {
        use std::sync::atomic::{AtomicI64, Ordering};
        static NEXT: AtomicI64 = AtomicI64::new(1);
        NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .ok()
            .map(Self)
    }
}

/// One live subscription: the canonical id it was opened under and the attribute it watches.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Subscription {
    pub(crate) id: SubscriptionId,
    pub(crate) instance: i32,
}

/// Pending GATT service discovery tracked on a connected link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PendingDiscovery {
    pub(crate) command: CommandId,
    pub(crate) session: GattSessionId,
    /// True once `BluetoothGatt.discoverServices()` has been handed to JNI.
    /// False while discovery waits behind in-flight local `ClearNotification` cleanup.
    pub(crate) dispatched: bool,
}

impl PendingDiscovery {
    pub(crate) const fn dispatched(command: CommandId, session: GattSessionId) -> Self {
        Self {
            command,
            session,
            dispatched: true,
        }
    }

    pub(crate) const fn waiting_for_cleanup(command: CommandId, session: GattSessionId) -> Self {
        Self {
            command,
            session,
            dispatched: false,
        }
    }
}

pub(crate) struct Link {
    pub(crate) client: ClientId,
    pub(crate) peripheral_id: PeripheralId,
    pub(crate) phase: LinkPhase,
    /// Pending `connect` command, cleared once the link transitions to `Connected`.
    pub(crate) connect_command: Option<CommandId>,
    /// The normalized framework address this link names (upper-case MAC).
    pub(crate) address: String,
    pub(crate) topology: Option<Topology>,
    pub(crate) gatt_session: Option<GattSessionId>,
    /// Pending service discovery while either waiting behind local notification cleanup or
    /// awaiting `onServicesDiscovered`. Replaces `gatt_session` only on success.
    pub(crate) pending_discovery: Option<PendingDiscovery>,
    /// In-flight `BluetoothGatt.refresh()` command executing outside the state lock; fences
    /// concurrent `discover_gatt`, `refresh_gatt_cache`, and session-bound GATT I/O and lets
    /// `cancel_operation` report `NotCancellable` while it is in flight.
    pub(crate) refreshing_gatt: Option<CommandId>,
    /// In-flight `BluetoothGatt.requestConnectionPriority()` command executing outside the state
    /// lock. Link-level, so it does not fence GATT I/O; tracked so retirement settles its terminal
    /// exactly once instead of letting a late JNI result report success on a dead link.
    pub(crate) pending_priority: Option<CommandId>,
    pub(crate) io: OperationLane<Io>,
    pub(crate) watchdog: WatchdogSlot<WatchdogKind>,
    /// Retired in-flight GATT I/O and/or discovery whose stale callbacks must drain before new
    /// session work or `discoverServices()` may reuse this client.
    pub(crate) orphans: OrphanFence<Io, CommandId>,
    /// Local registration can outlive both the descriptor callback and its GATT session.
    pub(crate) notification_work: HashMap<i32, NotificationPhase>,
    pub(crate) notification_watchdog: WatchdogSlot<()>,
    /// The subscriptions this link holds, by characteristic.
    pub(crate) subscriptions: HashMap<GattCharacteristicId, Subscription>,
    /// The ATT MTU the platform last reported; 23 is the BLE default before negotiation.
    pub(crate) mtu: u16,
}

impl Link {
    pub(crate) fn new(
        client: ClientId,
        peripheral_id: PeripheralId,
        connect_command: CommandId,
        address: String,
    ) -> Self {
        Self {
            client,
            peripheral_id,
            phase: LinkPhase::Connecting,
            connect_command: Some(connect_command),
            address,
            topology: None,
            gatt_session: None,
            pending_discovery: None,
            refreshing_gatt: None,
            pending_priority: None,
            io: OperationLane::new(),
            watchdog: WatchdogSlot::new(),
            orphans: OrphanFence::new(),
            notification_work: HashMap::new(),
            notification_watchdog: WatchdogSlot::new(),
            subscriptions: HashMap::new(),
            mtu: 23,
        }
    }

    pub(crate) fn discovery_blocks_io(&self) -> bool {
        self.pending_discovery.is_some() || self.orphans.has_discovery()
    }

    /// Whether the single per-link request slot is free to start the next queued operation.
    pub(crate) fn is_free(&self) -> bool {
        self.io.active().is_none()
            && self.notification_work.is_empty()
            && !self.orphans.has_io()
            && !self.discovery_blocks_io()
            && self.refreshing_gatt.is_none()
            && self.watchdog.active().is_none()
    }

    /// Whether this link has queued I/O or a deferred discovery waiting to dispatch once a fence
    /// (such as `refreshing_gatt` or local cleanup) clears.
    pub(crate) fn has_undispatched_work(&self) -> bool {
        self.io.has_pending()
            || self
                .pending_discovery
                .is_some_and(|pending| !pending.dispatched)
    }

    pub(crate) fn clear_orphan(&mut self, connection: u64, timers: Option<&TimerHandle>) {
        let _ = self.orphans.clear_all(timers, connection);
    }

    pub(crate) fn clear_orphan_io(&mut self, connection: u64, timers: Option<&TimerHandle>) {
        let _ = self.orphans.take_io(timers, connection);
    }

    pub(crate) fn clear_orphan_discovery(&mut self, connection: u64, timers: Option<&TimerHandle>) {
        let _ = self.orphans.take_discovery(timers, connection);
    }

    pub(crate) fn clear_notification_work(
        &mut self,
        connection: u64,
        timers: Option<&TimerHandle>,
    ) {
        self.notification_work.clear();
        self.notification_watchdog.disarm(timers, connection);
    }

    /// Ends the committed GATT session after the platform invalidated it, leaving the link up.
    ///
    /// Retires the in-flight discovery and every session-bound exchange (active or queued) with
    /// `error`; link-level exchanges (RSSI, MTU) are not addressed through the session and keep
    /// their place. Subscriptions end, the topology is dropped, and the session that was committed
    /// (if any) is returned so the caller can announce it — after these terminals.
    pub(crate) fn invalidate_session(
        &mut self,
        connection: u64,
        timers: Option<&TimerHandle>,
        error: &BleEventError,
        events: &mut Vec<BleEvent>,
        cleanup: &mut Vec<i32>,
    ) -> (Option<GattSessionId>, bool) {
        let fenced_discovery = if let Some(pending) = self.pending_discovery.take() {
            events.push(bleng_backend_kit::command_completed(
                pending.command,
                Some(error.clone()),
            ));
            if pending.dispatched {
                self.orphans.set_discovery_unarmed(pending.command);
                true
            } else {
                false
            }
        } else {
            false
        };
        let retired_active = self.io.retire_where(Io::is_session_bound, error, events);
        let fenced_io = if let Some(active) = retired_active {
            if let Io::Subscribe {
                target,
                mode: Some(_),
                ..
            } = &active
            {
                cleanup.push(target.characteristic_instance);
            }
            self.orphans.set_io_unarmed(active);
            true
        } else {
            false
        };
        let fenced = fenced_io || fenced_discovery;
        // The slot's deadline belonged to whatever was just retired; a surviving link-level
        // exchange keeps its own.
        if self.io.active().is_none() {
            self.watchdog.disarm(timers, connection);
        }
        cleanup.extend(self.subscriptions.drain().map(|(_, sub)| sub.instance));
        self.topology = None;
        (self.gatt_session.take(), fenced)
    }

    /// Clears an in-flight connection-priority request if this link generation still owns it.
    ///
    /// Returns `false` once retirement already settled the command, so the late JNI caller never
    /// emits a second terminal for a link that is gone or was replaced.
    pub(crate) fn settle_priority(&mut self, client: ClientId, command: CommandId) -> bool {
        if self.client != client || self.pending_priority != Some(command) {
            return false;
        }
        self.pending_priority = None;
        true
    }

    /// Clears an in-flight cache refresh if this link generation still owns it.
    ///
    /// Returns `false` once retirement already settled the command, so the late JNI caller never
    /// emits a second terminal for a link that is gone or was replaced.
    pub(crate) fn settle_refresh(&mut self, client: ClientId, command: CommandId) -> bool {
        if self.client != client || self.refreshing_gatt != Some(command) {
            return false;
        }
        self.refreshing_gatt = None;
        true
    }

    /// Retires the active operation, every queued operation, any in-flight discovery, any
    /// in-flight one-shot link call, and subscriptions, disarming the link's watchdog.
    pub(crate) fn retire_all(
        &mut self,
        connection: u64,
        timers: Option<&TimerHandle>,
        active_error: &BleEventError,
        queued_error: &BleEventError,
        events: &mut Vec<BleEvent>,
    ) {
        if let Some(pending) = self.pending_discovery.take() {
            events.push(bleng_backend_kit::command_completed(
                pending.command,
                Some(active_error.clone()),
            ));
        }
        if let Some(command) = self.pending_priority.take() {
            events.push(bleng_backend_kit::command_completed(
                command,
                Some(active_error.clone()),
            ));
        }
        if let Some(command) = self.refreshing_gatt.take() {
            events.push(bleng_backend_kit::command_completed(
                command,
                Some(active_error.clone()),
            ));
        }
        self.io
            .retire(active_error.clone(), queued_error.clone(), events);
        self.clear_orphan(connection, timers);
        self.clear_notification_work(connection, timers);
        self.subscriptions.clear();
        self.watchdog.disarm(timers, connection);
    }
}

fn aborted_error() -> BleEventError {
    bleng_backend_kit::event_error(
        BleErrorCategory::OperationAborted,
        "the Android link retired a queued operation",
    )
}

fn link_ended_error() -> BleEventError {
    bleng_backend_kit::event_error(BleErrorCategory::Connection, "the Android link ended")
}

/// Handles `BluetoothGattCallback.onConnectionStateChange`.
///
/// Returns native cleanup actions (`ReleaseClient`, `DisconnectGatt`, `UnwatchBonds`) to execute
/// after releasing the state lock.
pub(crate) fn on_connection_state(
    state: &mut crate::model::State,
    connection: u64,
    status: i32,
    new_state: i32,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    let mut actions = Vec::new();
    let connection_id = ConnectionId { value: connection };
    let Some(link) = state.links.get_mut(&connection) else {
        return actions;
    };
    if new_state == STATE_CONNECTED {
        match link.phase {
            LinkPhase::Connecting => {
                let failed = (status != GATT_SUCCESS).then(|| gatt_status_error(status, false));
                let command = link.connect_command.take();
                match failed {
                    None => {
                        link.phase = LinkPhase::Connected;
                        events.push(BleEvent::ConnectionStateChanged {
                            command_id: command,
                            connection_id,
                            result: ConnectionStateResult::Ok {
                                state: ConnectionState::Connected,
                            },
                        });
                        if let Some(command) = command {
                            events.push(bleng_backend_kit::command_completed(command, None));
                        }
                    }
                    Some(error) => {
                        let timers = state.timers.clone();
                        let Some(mut link) = state.remove_link(connection) else {
                            return actions;
                        };
                        link.retire_all(
                            connection,
                            timers.as_ref(),
                            &error,
                            &aborted_error(),
                            events,
                        );
                        events.push(BleEvent::ConnectionStateChanged {
                            command_id: command,
                            connection_id,
                            result: ConnectionStateResult::Err {
                                error: error.clone(),
                            },
                        });
                        if let Some(command) = command {
                            events.push(bleng_backend_kit::command_completed(command, Some(error)));
                        }
                        actions.push(NativeAction::ReleaseClient(link.client));
                    }
                }
            }
            LinkPhase::Disconnecting { .. } => {
                // Connected while a disconnect was already in flight: request disconnect again.
                actions.push(NativeAction::DisconnectGatt(link.client));
            }
            LinkPhase::Connected => {}
        }
        return actions;
    }
    if new_state != STATE_DISCONNECTED {
        return actions;
    }

    let failure = (status != GATT_SUCCESS).then(|| gatt_status_error(status, false));
    let timers = state.timers.clone();
    let Some(mut link) = state.remove_link(connection) else {
        return actions;
    };
    let link_error = failure.clone().unwrap_or_else(link_ended_error);
    link.retire_all(
        connection,
        timers.as_ref(),
        &link_error,
        &aborted_error(),
        events,
    );

    match link.phase {
        LinkPhase::Connecting => {
            let connect_cmd = link.connect_command;
            events.push(BleEvent::ConnectionStateChanged {
                command_id: connect_cmd,
                connection_id,
                result: ConnectionStateResult::Err {
                    error: link_error.clone(),
                },
            });
            if let Some(connect_cmd) = connect_cmd {
                events.push(bleng_backend_kit::command_completed(
                    connect_cmd,
                    Some(link_error.clone()),
                ));
            }
        }
        LinkPhase::Connected => {
            events.push(BleEvent::ConnectionStateChanged {
                command_id: None,
                connection_id,
                result: match failure {
                    Some(error) => ConnectionStateResult::Err { error },
                    None => ConnectionStateResult::Ok {
                        state: ConnectionState::Disconnected,
                    },
                },
            });
        }
        LinkPhase::Disconnecting { command } => {
            bleng_backend_kit::push_disconnect_succeeded(events, command, connection_id);
        }
    }

    // A CreateBond request cannot outlive the link it was made on. By contrast, Android's
    // `BluetoothDevice.removeBond()` disconnects the ACL link (HCI status 22) *before*
    // broadcasting `ACTION_BOND_STATE_CHANGED (BOND_NONE)`, so keep an in-flight RemoveBond
    // pending until that broadcast (or its watchdog) settles it truthfully.
    state.retire_create_bond_for_link(&link.address, connection, link_error, events, &mut actions);

    actions.push(NativeAction::ReleaseClient(link.client));
    actions
}

/// A callback or adapter loss may already have retired this client while JNI was unlocked.
pub(crate) fn on_disconnect_dispatch_failed(
    state: &mut crate::model::State,
    client: ClientId,
    error: BleEventError,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    let Some(connection) = state.connection_for(client) else {
        return Vec::new();
    };
    let LinkPhase::Disconnecting { command } = state.links[&connection].phase else {
        return Vec::new();
    };
    let mut link = state
        .remove_link(connection)
        .expect("matched disconnect client");
    link.retire_all(connection, state.timers.as_ref(), &error, &error, events);
    bleng_backend_kit::push_disconnect_failed(
        events,
        command,
        ConnectionId { value: connection },
        error.clone(),
    );
    let mut actions = Vec::new();
    state.retire_create_bond_for_link(&link.address, connection, error, events, &mut actions);
    actions.push(NativeAction::ReleaseClient(client));
    actions
}

fn service_changed_error() -> BleEventError {
    bleng_backend_kit::event_error(
        BleErrorCategory::Gatt,
        "the peer's GATT database changed (Service Changed); the session was invalidated",
    )
}

fn cache_refreshed_error() -> BleEventError {
    bleng_backend_kit::event_error(
        BleErrorCategory::Gatt,
        "the connection's GATT cache was refreshed; the session was invalidated",
    )
}

fn invalidate_connected_session(
    state: &mut crate::model::State,
    connection: u64,
    error: &BleEventError,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    let mut actions = Vec::new();
    let timers = state.timers.clone();
    let Some(link) = state.links.get_mut(&connection) else {
        return actions;
    };
    if link.phase != LinkPhase::Connected {
        return actions;
    }
    let mut cleanup = Vec::new();
    let (invalidated, fenced) =
        link.invalidate_session(connection, timers.as_ref(), error, events, &mut cleanup);
    let drive = !link.orphans.is_busy() && link.io.has_pending();
    if fenced {
        let _ = state.arm_orphan_watchdog(connection);
    }
    for instance in cleanup {
        queue_notification_cleanup(state, connection, instance, &mut actions);
    }
    if drive {
        actions.push(NativeAction::DriveIo(connection));
    }
    if let Some(gatt_session_id) = invalidated {
        events.push(BleEvent::GattInvalidated {
            connection_id: ConnectionId { value: connection },
            gatt_session_id,
        });
    }
    actions
}

/// Handles `BluetoothGattCallback.onServiceChanged` (API 31+).
///
/// Only a connected link has a session to lose: a connecting link has none yet, and a
/// disconnecting one is already retiring everything with the link's own terminal. The event is
/// emitted once per committed session — the session is cleared here, so a repeated callback finds
/// nothing to announce — and only after the retired operations' terminals.
pub(crate) fn on_service_changed(
    state: &mut crate::model::State,
    connection: u64,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    invalidate_connected_session(state, connection, &service_changed_error(), events)
}

/// Drops any committed GATT session after `BluetoothGatt.refresh()` succeeds so old handles cannot
/// be reused against the wiped platform attribute table.
pub(crate) fn on_gatt_cache_refreshed(
    state: &mut crate::model::State,
    connection: u64,
    client: ClientId,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    // refresh() runs outside the lock. Never invalidate a different GATT client.
    if state.connection_for(client) != Some(connection) {
        return Vec::new();
    }
    invalidate_connected_session(state, connection, &cache_refreshed_error(), events)
}

/// Settles a `connect` whose framework call failed synchronously, after its link was inserted.
///
/// A `disconnect` may have raced in between (the link was already visible), so a link found
/// `Disconnecting` also settles that command: the link it asked to end never came up.
pub(crate) fn on_connect_dispatch_failed(
    state: &mut crate::model::State,
    connection: u64,
    client: ClientId,
    connect_command: CommandId,
    error: &BleEventError,
    events: &mut Vec<BleEvent>,
) {
    if state
        .links
        .get(&connection)
        .is_none_or(|link| link.client != client)
    {
        return;
    }
    let connection_id = ConnectionId { value: connection };
    let timers = state.timers.clone();
    let Some(mut link) = state.remove_link(connection) else {
        return;
    };
    link.retire_all(connection, timers.as_ref(), error, error, events);
    let disconnect = match link.phase {
        LinkPhase::Disconnecting { command, .. } => Some(command),
        LinkPhase::Connecting | LinkPhase::Connected => None,
    };
    if let Some(command) = disconnect {
        events.push(bleng_backend_kit::command_completed(
            connect_command,
            Some(error.clone()),
        ));
        bleng_backend_kit::push_disconnect_succeeded(events, command, connection_id);
        return;
    }
    bleng_backend_kit::push_connect_failed(events, connect_command, connection_id, error.clone());
}

/// Claims a queued discovery waiting behind local `ClearNotification` cleanup once the link's
/// cleanup, orphan fences, and active I/O slot are all clear.
pub(crate) fn take_pending_discovery_to_dispatch(
    state: &mut crate::model::State,
    connection: u64,
) -> Option<(ClientId, CommandId)> {
    let link = state.links.get_mut(&connection)?;
    if link.phase != LinkPhase::Connected
        || link.refreshing_gatt.is_some()
        || !link.notification_work.is_empty()
        || link.orphans.is_busy()
        || link.io.active().is_some()
    {
        return None;
    }
    let pending = link.pending_discovery.as_mut()?;
    if pending.dispatched {
        return None;
    }
    pending.dispatched = true;
    Some((link.client, pending.command))
}

/// A refused `discoverServices` owes no callback. Invalidation may have already settled the
/// command while JNI ran outside the lock, or the client may have been replaced entirely.
pub(crate) fn on_discovery_dispatch_failed(
    state: &mut crate::model::State,
    connection: u64,
    client: ClientId,
    command: CommandId,
    error: BleEventError,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    let Some(link) = state.links.get_mut(&connection) else {
        return Vec::new();
    };
    if link.client != client || link.phase != LinkPhase::Connected {
        return Vec::new();
    }
    if link
        .pending_discovery
        .is_some_and(|pending| pending.command == command)
    {
        link.pending_discovery = None;
        link.watchdog.disarm(state.timers.as_ref(), connection);
        events.push(bleng_backend_kit::command_completed(command, Some(error)));
    } else if link.orphans.discovery() == Some(&command) {
        link.clear_orphan_discovery(connection, state.timers.as_ref());
    } else {
        return Vec::new();
    }
    vec![NativeAction::DriveIo(connection)]
}

/// Handles `BluetoothGattCallback.onServicesDiscovered`.
///
/// The previous `gatt_session`, `topology`, and `subscriptions` remain committed until discovery
/// succeeds; on success, they are atomically replaced.
pub(crate) fn on_services_discovered(
    state: &mut crate::model::State,
    connection: u64,
    status: i32,
    blob: &[u8],
    invalidated: bool,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    let timers = state.timers.clone();
    let Some(link) = state.links.get_mut(&connection) else {
        return Vec::new();
    };
    if link.orphans.has_discovery() {
        link.clear_orphan_discovery(connection, timers.as_ref());
        return vec![NativeAction::DriveIo(connection)];
    }
    let Some(pending) = link.pending_discovery.filter(|pending| pending.dispatched) else {
        return Vec::new();
    };
    link.pending_discovery = None;
    let (command, session) = (pending.command, pending.session);
    let drive_io = link.io.has_pending();
    state.cancel_watchdog(connection);
    if invalidated {
        events.push(bleng_backend_kit::command_completed(
            command,
            Some(service_changed_error()),
        ));
        return if drive_io {
            vec![NativeAction::DriveIo(connection)]
        } else {
            Vec::new()
        };
    }
    if status != GATT_SUCCESS {
        events.push(bleng_backend_kit::command_completed(
            command,
            Some(gatt_status_error(status, true)),
        ));
        return if drive_io {
            vec![NativeAction::DriveIo(connection)]
        } else {
            Vec::new()
        };
    }
    match discover_topology(state, connection, session, blob) {
        Ok((topology, database)) => {
            if let Some(link) = state.links.get_mut(&connection) {
                link.gatt_session = Some(session);
                link.topology = Some(topology);
                link.subscriptions.clear();
            }
            events.push(BleEvent::GattDiscovered {
                command_id: command,
                database,
            });
            events.push(bleng_backend_kit::command_completed(command, None));
        }
        Err(error) => {
            events.push(bleng_backend_kit::command_completed(command, Some(error)));
        }
    }
    if drive_io {
        vec![NativeAction::DriveIo(connection)]
    } else {
        Vec::new()
    }
}
