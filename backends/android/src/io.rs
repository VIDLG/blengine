//! Serialized per-link Android GATT I/O lane, out-of-lock native dispatch, and callbacks.
//!
//! Nothing in this module invokes JNI directly: every state transition returns [`NativeAction`]s
//! or an [`IoDispatch`] that the caller executes after releasing the state mutex. That eliminates
//! holding the state mutex across Binder calls and lets every state transition run under host unit
//! tests on macOS.

use bleng_backend_kit::lane::QueuedOperation;
use bleng_core::{
    BleErrorCategory, BleEvent, BleEventError, CancelOutcome, CharacteristicProperties, CommandId,
    ConnectionId, GattCharacteristicId, GattDescriptorId, GattSessionId, MtuInfo, NotificationMode,
    NotificationModeRequest, NotificationState, PhyInfo, SubscriptionId,
};

use crate::link::{ClientId, GATT_SUCCESS, LinkPhase, Subscription, WatchdogKind};
use crate::mapper::{decode_phy, gatt_status_error};
use crate::topology::DescriptorTarget;

/// One side effect to run against the Java seam *after* releasing the state lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NativeAction {
    ReleaseClient(ClientId),
    DisconnectGatt(ClientId),
    ClearNotification(NotificationTicket),
    /// The pending bond set emptied: reconcile the bond-state receiver against it.
    UnwatchBonds,
    /// Clear and zero any pending pairing PIN staged in `BlengSeam.pendingPins` for this request.
    ClearPendingPin {
        address: String,
        token: i64,
    },
    /// Stop the active framework LE scan (for example when the radio powers off).
    StopScan(ClientId),
    DriveIo(u64),
}

/// A callback (including invalidation) can arrive before the submitting JNI call returns.
/// Defer its unregister to the submitter in that case. Never wait on a Binder callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotificationPhase {
    Submitting,
    CleanupAfterSubmit,
    Pending,
    Cleaning,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NotificationTicket {
    pub(crate) client: ClientId,
    pub(crate) instance: i32,
    pub(crate) generation: u64,
}

impl NotificationTicket {
    fn reserve(
        state: &mut crate::model::State,
        connection: u64,
        instance: i32,
        phase: NotificationPhase,
    ) -> Self {
        let link = state
            .links
            .get_mut(&connection)
            .expect("live notification client");
        // One deadline covers the whole batch. Adding an invalidated subscription must not
        // extend it or disturb an independent orphan / link-level operation deadline.
        let generation = match link.notification_watchdog.active() {
            Some((token, ())) => token,
            None => link.notification_watchdog.arm(
                state.timers.as_ref(),
                connection,
                (),
                state.io_timeout,
                &mut state.next_watchdog,
            ),
        };
        link.notification_work.insert(instance, phase);
        Self {
            client: link.client,
            instance,
            generation,
        }
    }

    fn current(self, state: &mut crate::model::State) -> Option<(u64, &mut crate::link::Link)> {
        let connection = state.connection_for(self.client)?;
        let link = state.links.get_mut(&connection)?;
        (link.notification_watchdog.active() == Some((self.generation, ())))
            .then_some((connection, link))
    }

    pub(crate) fn rollback_enable(self, state: &mut crate::model::State) {
        if let Some((_, link)) = self.current(state)
            && let Some(phase @ NotificationPhase::Submitting) =
                link.notification_work.get_mut(&self.instance)
        {
            *phase = NotificationPhase::CleanupAfterSubmit;
        }
    }

    pub(crate) fn claim_cleanup(self, state: &mut crate::model::State) -> bool {
        let Some((_, link)) = self.current(state) else {
            return false;
        };
        let Some(phase @ NotificationPhase::Pending) =
            link.notification_work.get_mut(&self.instance)
        else {
            return false;
        };
        *phase = NotificationPhase::Cleaning;
        true
    }

    pub(crate) fn finish_submission(self, state: &mut crate::model::State) -> Option<Self> {
        let (_, link) = self.current(state)?;
        if let Some(phase @ NotificationPhase::CleanupAfterSubmit) =
            link.notification_work.get_mut(&self.instance)
        {
            *phase = NotificationPhase::Pending;
            return Some(self);
        }
        self.release(state, NotificationPhase::Submitting);
        None
    }

    pub(crate) fn finish_cleanup(self, state: &mut crate::model::State) -> Option<u64> {
        self.release(state, NotificationPhase::Cleaning)
    }

    fn release(self, state: &mut crate::model::State, expected: NotificationPhase) -> Option<u64> {
        let timers = state.timers.clone();
        let (connection, link) = self.current(state)?;
        if link.notification_work.get(&self.instance) != Some(&expected) {
            return None;
        }
        link.notification_work.remove(&self.instance);
        if !link.notification_work.is_empty() {
            return None;
        }
        link.notification_watchdog
            .disarm(timers.as_ref(), connection);
        Some(connection)
    }
}

pub(crate) fn queue_notification_cleanup(
    state: &mut crate::model::State,
    connection: u64,
    instance: i32,
    actions: &mut Vec<NativeAction>,
) {
    let Some(link) = state.links.get_mut(&connection) else {
        return;
    };
    if let Some(phase) = link.notification_work.get_mut(&instance) {
        if *phase == NotificationPhase::Submitting {
            *phase = NotificationPhase::CleanupAfterSubmit;
        }
        return;
    }
    let ticket =
        NotificationTicket::reserve(state, connection, instance, NotificationPhase::Pending);
    actions.push(NativeAction::ClearNotification(ticket));
}

/// One GATT operation popped into the active slot and ready to send over JNI outside the lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IoDispatch {
    pub(crate) client: ClientId,
    pub(crate) command: CommandId,
    pub(crate) call: IoNativeCall,
    pub(crate) notification: Option<NotificationTicket>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum IoNativeCall {
    Read {
        instance: i32,
    },
    Write {
        instance: i32,
        value: Vec<u8>,
        without_response: bool,
    },
    ReadDescriptor {
        target: DescriptorTarget,
    },
    WriteDescriptor {
        target: DescriptorTarget,
        value: Vec<u8>,
    },
    Subscribe {
        target: DescriptorTarget,
        enable: bool,
        value: Vec<u8>,
    },
    Rssi,
    Mtu {
        request: u16,
    },
    ReadPhy,
    SetPreferredPhy {
        tx_mask: i32,
        rx_mask: i32,
        phy_options: i32,
    },
}

/// One exchange waiting for its callback.
#[derive(Debug)]
pub(crate) enum Io {
    Read {
        command: CommandId,
        characteristic: GattCharacteristicId,
        instance: i32,
    },
    Write {
        command: CommandId,
        characteristic: GattCharacteristicId,
        instance: i32,
        value: Vec<u8>,
        without_response: bool,
    },
    ReadDescriptor {
        command: CommandId,
        characteristic: GattCharacteristicId,
        descriptor: GattDescriptorId,
        target: DescriptorTarget,
    },
    WriteDescriptor {
        command: CommandId,
        characteristic: GattCharacteristicId,
        descriptor: GattDescriptorId,
        target: DescriptorTarget,
        value: Vec<u8>,
    },
    Subscribe {
        command: CommandId,
        subscription: SubscriptionId,
        characteristic: GattCharacteristicId,
        target: DescriptorTarget,
        /// `None` for a disable: the terminal reports `Disabled`, not a mode.
        mode: Option<NotificationMode>,
        value: Vec<u8>,
    },
    Rssi {
        command: CommandId,
    },
    Mtu {
        command: CommandId,
        request: u16,
    },
    ReadPhy {
        command: CommandId,
    },
    SetPreferredPhy {
        command: CommandId,
        tx_mask: i32,
        rx_mask: i32,
        phy_options: i32,
    },
}

/// What a framework callback must name to complete exactly the active operation.
///
/// RSSI, MTU, PHY read, and PHY update are keyed apart: Android delivers `onMtuChanged` and
/// `onPhyUpdate` for peer-initiated exchanges too, so unsolicited link callbacks must never
/// complete another active operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IoKey {
    CharacteristicRead(i32),
    CharacteristicWrite(i32),
    DescriptorRead(DescriptorTarget),
    DescriptorWrite(DescriptorTarget),
    Rssi,
    Mtu,
    PhyRead,
    PhyUpdate,
}

impl QueuedOperation for Io {
    fn command_id(&self) -> CommandId {
        match self {
            Self::Read { command, .. }
            | Self::Write { command, .. }
            | Self::ReadDescriptor { command, .. }
            | Self::WriteDescriptor { command, .. }
            | Self::Subscribe { command, .. }
            | Self::Rssi { command }
            | Self::Mtu { command, .. }
            | Self::ReadPhy { command }
            | Self::SetPreferredPhy { command, .. } => *command,
        }
    }
}

impl Io {
    pub(crate) fn key(&self) -> IoKey {
        match self {
            Self::Read { instance, .. } => IoKey::CharacteristicRead(*instance),
            Self::Write { instance, .. } => IoKey::CharacteristicWrite(*instance),
            Self::ReadDescriptor { target, .. } => IoKey::DescriptorRead(*target),
            Self::WriteDescriptor { target, .. } | Self::Subscribe { target, .. } => {
                IoKey::DescriptorWrite(*target)
            }
            Self::Rssi { .. } => IoKey::Rssi,
            Self::Mtu { .. } => IoKey::Mtu,
            Self::ReadPhy { .. } => IoKey::PhyRead,
            Self::SetPreferredPhy { .. } => IoKey::PhyUpdate,
        }
    }

    /// Whether this exchange addresses an attribute of the committed GATT session (and therefore
    /// dies with it), rather than the link itself.
    pub(crate) fn is_session_bound(&self) -> bool {
        !matches!(
            self,
            Self::Rssi { .. }
                | Self::Mtu { .. }
                | Self::ReadPhy { .. }
                | Self::SetPreferredPhy { .. }
        )
    }

    fn to_native_call(&self) -> IoNativeCall {
        match self {
            Self::Read { instance, .. } => IoNativeCall::Read {
                instance: *instance,
            },
            Self::Write {
                instance,
                value,
                without_response,
                ..
            } => IoNativeCall::Write {
                instance: *instance,
                value: value.clone(),
                without_response: *without_response,
            },
            Self::ReadDescriptor { target, .. } => IoNativeCall::ReadDescriptor { target: *target },
            Self::WriteDescriptor { target, value, .. } => IoNativeCall::WriteDescriptor {
                target: *target,
                value: value.clone(),
            },
            Self::Subscribe {
                target,
                mode,
                value,
                ..
            } => IoNativeCall::Subscribe {
                target: *target,
                enable: mode.is_some(),
                value: value.clone(),
            },
            Self::Rssi { .. } => IoNativeCall::Rssi,
            Self::Mtu { request, .. } => IoNativeCall::Mtu { request: *request },
            Self::ReadPhy { .. } => IoNativeCall::ReadPhy,
            Self::SetPreferredPhy {
                tx_mask,
                rx_mask,
                phy_options,
                ..
            } => IoNativeCall::SetPreferredPhy {
                tx_mask: *tx_mask,
                rx_mask: *rx_mask,
                phy_options: *phy_options,
            },
        }
    }
}

/// Pops the next queued operation into the active slot and arms the watchdog, returning the
/// native call to perform after releasing the lock.
pub(crate) fn take_next_to_dispatch(
    state: &mut crate::model::State,
    connection: u64,
) -> Option<IoDispatch> {
    let (client, command, call) = {
        let link = state.links.get_mut(&connection)?;
        if link.phase != LinkPhase::Connected || !link.is_free() {
            return None;
        }
        let next = link.io.pop_front()?;
        let command = next.command_id();
        let call = next.to_native_call();
        let client = link.client;
        link.io.set_active(next);
        (client, command, call)
    };
    let _ = state.arm_watchdog(connection, WatchdogKind::Io);
    let notification = match &call {
        IoNativeCall::Subscribe { target, .. } => Some(NotificationTicket::reserve(
            state,
            connection,
            target.characteristic_instance,
            NotificationPhase::Submitting,
        )),
        _ => None,
    };
    Some(IoDispatch {
        client,
        command,
        call,
        notification,
    })
}

/// Records a synchronous JNI dispatch failure for either the active operation or an orphan
/// operation that was moved to the orphan fence while JNI was running outside the lock.
pub(crate) fn on_dispatch_failed(
    state: &mut crate::model::State,
    connection: u64,
    command: CommandId,
    error: BleEventError,
    events: &mut Vec<BleEvent>,
) {
    let timers = state.timers.clone();
    if let Some(link) = state.links.get_mut(&connection)
        && link
            .orphans
            .io()
            .is_some_and(|op| op.command_id() == command)
    {
        // The operation was already retired by `onServiceChanged`/`refreshGatt`, and JNI failed
        // synchronously so Android will never emit a callback. Lift the orphan fence immediately.
        link.clear_orphan_io(connection, timers.as_ref());
        return;
    }
    let matches = state
        .links
        .get(&connection)
        .and_then(|link| link.io.active())
        .is_some_and(|op| op.command_id() == command);
    if !matches {
        return;
    }
    if let Some(link) = state.links.get_mut(&connection) {
        let _ = link.io.take_active();
    }
    state.cancel_watchdog(connection);
    events.push(bleng_backend_kit::command_completed(command, Some(error)));
}

/// Cancels a pending connect or queued GATT operation, or reports `NotCancellable`/`NotInFlight`.
pub(crate) fn cancel_queued(
    state: &mut crate::model::State,
    target: CommandId,
    events: &mut Vec<BleEvent>,
) -> (CancelOutcome, Vec<NativeAction>) {
    if state.init_command == Some(target)
        || state
            .scan_start
            .as_ref()
            .is_some_and(|pending| pending.command == target)
    {
        return (CancelOutcome::NotCancellable, Vec::new());
    }
    if state
        .pending_bonds
        .values()
        .any(|bond| bond.command == target)
    {
        return (CancelOutcome::NotCancellable, Vec::new());
    }
    let pending_connect = state.links.iter().find_map(|(&connection, link)| {
        (link.phase == LinkPhase::Connecting && link.connect_command == Some(target))
            .then_some(connection)
    });
    if let Some(connection) = pending_connect {
        let mut actions = Vec::new();
        if let Some(link) = state.remove_link(connection) {
            let error = bleng_backend_kit::event_error(
                BleErrorCategory::Cancelled,
                "the pending Android connect was cancelled",
            );
            events.push(BleEvent::ConnectionStateChanged {
                command_id: Some(target),
                connection_id: ConnectionId { value: connection },
                result: bleng_core::ConnectionStateResult::Err {
                    error: error.clone(),
                },
            });
            events.push(bleng_backend_kit::command_completed(target, Some(error)));
            actions.push(NativeAction::ReleaseClient(link.client));
        }
        return (CancelOutcome::Requested, actions);
    }
    for link in state.links.values() {
        let is_disconnect = matches!(
            link.phase,
            LinkPhase::Disconnecting { command } if command == target
        );
        if link
            .io
            .active()
            .is_some_and(|operation| operation.command_id() == target)
            || link
                .pending_discovery
                .is_some_and(|pending| pending.command == target)
            || link.refreshing_gatt == Some(target)
            || link.pending_priority == Some(target)
            || link.connect_command == Some(target)
            || is_disconnect
        {
            return (CancelOutcome::NotCancellable, Vec::new());
        }
    }
    let connection_ids: Vec<u64> = state.links.keys().copied().collect();
    for connection in connection_ids {
        let outcome = state
            .links
            .get_mut(&connection)
            .and_then(|link| link.io.cancel(target, events));
        if let Some(outcome) = outcome {
            let actions = if outcome == CancelOutcome::Requested {
                vec![NativeAction::DriveIo(connection)]
            } else {
                Vec::new()
            };
            return (outcome, actions);
        }
    }
    if state.completed.contains(target) {
        return (CancelOutcome::AlreadyTerminal, Vec::new());
    }
    (CancelOutcome::NotInFlight, Vec::new())
}

// ---- framework callbacks ----------------------------------------------------------------------

/// Unified skeleton for every active GATT I/O callback: verify key, cancel watchdog, complete, and
/// return `DriveIo` plus any operation-specific native actions.
fn finish_active_io(
    state: &mut crate::model::State,
    connection: u64,
    key: IoKey,
    events: &mut Vec<BleEvent>,
    complete: impl FnOnce(&mut crate::model::State, Io, &mut Vec<BleEvent>, &mut Vec<NativeAction>),
) -> Vec<NativeAction> {
    let timers = state.timers.clone();
    if let Some(link) = state.links.get_mut(&connection)
        && link.orphans.io().is_some_and(|op| op.key() == key)
    {
        link.clear_orphan_io(connection, timers.as_ref());
        return vec![NativeAction::DriveIo(connection)];
    }
    let Some(active) = take_active(state, connection, key) else {
        return Vec::new();
    };
    state.cancel_watchdog(connection);
    let mut actions = Vec::new();
    complete(state, active, events, &mut actions);
    actions.push(NativeAction::DriveIo(connection));
    actions
}

pub(crate) fn on_characteristic_read(
    state: &mut crate::model::State,
    connection: u64,
    instance: i32,
    status: i32,
    value: Vec<u8>,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    finish_active_io(
        state,
        connection,
        IoKey::CharacteristicRead(instance),
        events,
        |state, active, events, _actions| {
            let Io::Read {
                command,
                characteristic,
                ..
            } = active
            else {
                push_unexpected(active, events);
                return;
            };
            let terminal = if status == GATT_SUCCESS {
                let session = session_of(state, connection);
                events.push(BleEvent::CharacteristicRead {
                    command_id: command,
                    connection_id: ConnectionId { value: connection },
                    gatt_session_id: session,
                    characteristic_id: characteristic,
                    value,
                });
                None
            } else {
                Some(gatt_status_error(status, true))
            };
            events.push(bleng_backend_kit::command_completed(command, terminal));
        },
    )
}

pub(crate) fn on_characteristic_write(
    state: &mut crate::model::State,
    connection: u64,
    instance: i32,
    status: i32,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    finish_active_io(
        state,
        connection,
        IoKey::CharacteristicWrite(instance),
        events,
        |state, active, events, _actions| {
            let Io::Write {
                command,
                characteristic,
                ..
            } = active
            else {
                push_unexpected(active, events);
                return;
            };
            let terminal = if status == GATT_SUCCESS {
                let session = session_of(state, connection);
                events.push(BleEvent::CharacteristicWritten {
                    command_id: command,
                    connection_id: ConnectionId { value: connection },
                    gatt_session_id: session,
                    characteristic_id: characteristic,
                });
                None
            } else {
                Some(gatt_status_error(status, true))
            };
            events.push(bleng_backend_kit::command_completed(command, terminal));
        },
    )
}

pub(crate) fn on_descriptor_read(
    state: &mut crate::model::State,
    connection: u64,
    target: DescriptorTarget,
    status: i32,
    value: Vec<u8>,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    finish_active_io(
        state,
        connection,
        IoKey::DescriptorRead(target),
        events,
        |state, active, events, _actions| {
            let Io::ReadDescriptor {
                command,
                characteristic,
                descriptor,
                ..
            } = active
            else {
                push_unexpected(active, events);
                return;
            };
            let terminal = if status == GATT_SUCCESS {
                let session = session_of(state, connection);
                events.push(BleEvent::DescriptorRead {
                    command_id: command,
                    connection_id: ConnectionId { value: connection },
                    gatt_session_id: session,
                    characteristic_id: characteristic,
                    descriptor_id: descriptor,
                    value,
                });
                None
            } else {
                Some(gatt_status_error(status, true))
            };
            events.push(bleng_backend_kit::command_completed(command, terminal));
        },
    )
}

pub(crate) fn on_descriptor_write(
    state: &mut crate::model::State,
    connection: u64,
    target: DescriptorTarget,
    status: i32,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    finish_active_io(
        state,
        connection,
        IoKey::DescriptorWrite(target),
        events,
        |state, active, events, actions| match active {
            Io::WriteDescriptor {
                command,
                characteristic,
                descriptor,
                ..
            } => {
                let terminal = if status == GATT_SUCCESS {
                    let session = session_of(state, connection);
                    events.push(BleEvent::DescriptorWritten {
                        command_id: command,
                        connection_id: ConnectionId { value: connection },
                        gatt_session_id: session,
                        characteristic_id: characteristic,
                        descriptor_id: descriptor,
                    });
                    None
                } else {
                    Some(gatt_status_error(status, true))
                };
                events.push(bleng_backend_kit::command_completed(command, terminal));
            }
            Io::Subscribe {
                command,
                subscription,
                characteristic,
                mode,
                ..
            } => {
                let session = session_of(state, connection);
                if status != GATT_SUCCESS {
                    // For a failed Enable, roll back the local registration we enabled before the
                    // CCCD write. For a failed Disable, the peer rejected turning off CCCD, so the
                    // existing subscription stays intact.
                    if mode.is_some()
                        && let Some(link) = state.links.get_mut(&connection)
                    {
                        link.subscriptions.remove(&characteristic);
                        queue_notification_cleanup(
                            state,
                            connection,
                            target.characteristic_instance,
                            actions,
                        );
                    }
                    events.push(bleng_backend_kit::command_completed(
                        command,
                        Some(gatt_status_error(status, true)),
                    ));
                } else {
                    let state_change = match mode {
                        Some(mode) => {
                            if let Some(link) = state.links.get_mut(&connection) {
                                link.subscriptions.insert(
                                    characteristic,
                                    Subscription {
                                        id: subscription,
                                        instance: target.characteristic_instance,
                                    },
                                );
                            }
                            NotificationState::Enabled {
                                actual_mode: Some(mode),
                            }
                        }
                        None => {
                            if let Some(link) = state.links.get_mut(&connection) {
                                link.subscriptions.remove(&characteristic);
                                queue_notification_cleanup(
                                    state,
                                    connection,
                                    target.characteristic_instance,
                                    actions,
                                );
                            }
                            NotificationState::Disabled
                        }
                    };
                    events.push(BleEvent::NotificationStateChanged {
                        command_id: command,
                        connection_id: ConnectionId { value: connection },
                        gatt_session_id: session,
                        subscription_id: subscription,
                        characteristic_id: characteristic,
                        state: state_change,
                    });
                    events.push(bleng_backend_kit::command_completed(command, None));
                }
            }
            other => push_unexpected(other, events),
        },
    )
}

pub(crate) fn on_rssi(
    state: &mut crate::model::State,
    connection: u64,
    rssi: i16,
    status: i32,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    finish_active_io(
        state,
        connection,
        IoKey::Rssi,
        events,
        |_state, active, events, _actions| {
            let Io::Rssi { command } = active else {
                push_unexpected(active, events);
                return;
            };
            let terminal = if status == GATT_SUCCESS {
                events.push(BleEvent::RssiRead {
                    command_id: command,
                    connection_id: ConnectionId { value: connection },
                    rssi,
                });
                None
            } else {
                Some(gatt_status_error(status, false))
            };
            events.push(bleng_backend_kit::command_completed(command, terminal));
        },
    )
}

/// Handles `BluetoothGattCallback.onMtuChanged`.
///
/// The callback also fires for an exchange the peer started, so it completes the active operation
/// only when that operation is this backend's own MTU request. Otherwise a successful report only
/// refreshes the link's cached MTU (what an MTU query answers) and touches nothing else.
pub(crate) fn on_mtu(
    state: &mut crate::model::State,
    connection: u64,
    mtu: u16,
    status: i32,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    let Some(link) = state.links.get_mut(&connection) else {
        return Vec::new();
    };
    if link.io.active().map(Io::key) != Some(IoKey::Mtu) {
        if status == GATT_SUCCESS {
            link.mtu = mtu;
        }
        return Vec::new();
    }
    finish_active_io(
        state,
        connection,
        IoKey::Mtu,
        events,
        |state, active, events, _actions| {
            let Io::Mtu { command, .. } = active else {
                push_unexpected(active, events);
                return;
            };
            let terminal = if status == GATT_SUCCESS {
                if let Some(link) = state.links.get_mut(&connection) {
                    link.mtu = mtu;
                }
                let payload = mtu.saturating_sub(3);
                events.push(BleEvent::MtuRead {
                    command_id: command,
                    connection_id: ConnectionId { value: connection },
                    info: MtuInfo {
                        mtu: Some(mtu),
                        maximum_write_with_response: Some(payload),
                        maximum_write_without_response: Some(payload),
                    },
                });
                None
            } else {
                Some(gatt_status_error(status, true))
            };
            events.push(bleng_backend_kit::command_completed(command, terminal));
        },
    )
}

fn finish_phy_callback(
    state: &mut crate::model::State,
    connection: u64,
    key: IoKey,
    tx_phy: i32,
    rx_phy: i32,
    status: i32,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    finish_active_io(
        state,
        connection,
        key,
        events,
        |_state, active, events, _actions| {
            let command = match active {
                Io::ReadPhy { command } | Io::SetPreferredPhy { command, .. } => command,
                other => {
                    push_unexpected(other, events);
                    return;
                }
            };
            let terminal = if status == GATT_SUCCESS {
                match (decode_phy(tx_phy), decode_phy(rx_phy)) {
                    (Some(tx), Some(rx)) => {
                        events.push(BleEvent::PhyRead {
                            command_id: command,
                            connection_id: ConnectionId { value: connection },
                            info: PhyInfo {
                                tx_phy: tx,
                                rx_phy: rx,
                            },
                        });
                        None
                    }
                    _ => Some(bleng_backend_kit::event_error(
                        BleErrorCategory::Internal,
                        format!(
                            "Android reported an unknown connection PHY (tx={tx_phy}, rx={rx_phy})"
                        ),
                    )),
                }
            } else {
                Some(gatt_status_error(status, false))
            };
            events.push(bleng_backend_kit::command_completed(command, terminal));
        },
    )
}

/// Handles `BluetoothGattCallback.onPhyRead`.
pub(crate) fn on_phy_read(
    state: &mut crate::model::State,
    connection: u64,
    tx_phy: i32,
    rx_phy: i32,
    status: i32,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    finish_phy_callback(
        state,
        connection,
        IoKey::PhyRead,
        tx_phy,
        rx_phy,
        status,
        events,
    )
}

/// Handles `BluetoothGattCallback.onPhyUpdate`.
///
/// The callback also fires for peer-initiated PHY updates (for example when a peripheral requests
/// LE 2M PHY), so unsolicited updates are ignored when no `SetPreferredPhy` operation is active.
pub(crate) fn on_phy_update(
    state: &mut crate::model::State,
    connection: u64,
    tx_phy: i32,
    rx_phy: i32,
    status: i32,
    events: &mut Vec<BleEvent>,
) -> Vec<NativeAction> {
    let Some(link) = state.links.get(&connection) else {
        return Vec::new();
    };
    if link.io.active().map(Io::key) != Some(IoKey::PhyUpdate) {
        return Vec::new();
    }
    finish_phy_callback(
        state,
        connection,
        IoKey::PhyUpdate,
        tx_phy,
        rx_phy,
        status,
        events,
    )
}

pub(crate) fn on_characteristic_changed(
    state: &mut crate::model::State,
    connection: u64,
    instance: i32,
    value: Vec<u8>,
    events: &mut Vec<BleEvent>,
) {
    let session = session_of(state, connection);
    let Some(link) = state.links.get(&connection) else {
        return;
    };
    let Some((characteristic, subscription)) = link
        .subscriptions
        .iter()
        .find(|(_, subscription)| subscription.instance == instance)
        .map(|(characteristic, subscription)| (*characteristic, *subscription))
    else {
        return;
    };
    events.push(BleEvent::NotificationReceived {
        connection_id: ConnectionId { value: connection },
        gatt_session_id: session,
        subscription_id: subscription.id,
        characteristic_id: characteristic,
        value,
    });
}

fn session_of(state: &crate::model::State, connection: u64) -> GattSessionId {
    state
        .links
        .get(&connection)
        .and_then(|link| link.gatt_session)
        .unwrap_or(GattSessionId { value: 0 })
}

fn take_active(state: &mut crate::model::State, connection: u64, key: IoKey) -> Option<Io> {
    let link = state.links.get_mut(&connection)?;
    if link.io.active()?.key() != key {
        return None;
    }
    link.io.take_active()
}

fn push_unexpected(operation: Io, events: &mut Vec<BleEvent>) {
    events.push(bleng_backend_kit::command_completed(
        operation.command_id(),
        Some(bleng_backend_kit::event_error(
            BleErrorCategory::Internal,
            "the Android callback does not match the operation it must complete",
        )),
    ));
}

/// The mode a requested subscription resolves to, or why the peer cannot serve it.
///
/// Android writes the CCCD directly, so unlike CoreBluetooth it may select Indication even on a
/// characteristic that also advertises Notify.
pub(crate) fn select_notification_mode(
    request: NotificationModeRequest,
    properties: CharacteristicProperties,
) -> Result<NotificationMode, &'static str> {
    bleng_backend_kit::notifications::select_notification_mode(request, properties, false)
}
