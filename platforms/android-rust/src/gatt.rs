//! One link: its phase, its discovered topology and its serialized GATT operation lane.
//!
//! Android delivers every GATT result through `BluetoothGattCallback` on a framework thread, and
//! the framework permits exactly one outstanding request per client. So a link owns a FIFO: one
//! operation is active, the rest wait, and a callback completes exactly the active one. Attribute
//! ids are allocated in [`crate::model::State`] and never reused, so a stale id from a previous
//! discovery can never address the new topology.

use std::collections::{HashMap, VecDeque};

use blehub::{
    BleErrorCategory, BleEvent, BleEventError, BondState, CancelOutcome, CharacteristicProperties,
    CommandId, ConnectionId, ConnectionState, ConnectionStateResult, GattCharacteristic,
    GattCharacteristicId, GattDatabase, GattDescriptor, GattDescriptorId, GattService,
    GattServiceId, GattSessionId, MtuInfo, NotificationMode, NotificationModeRequest,
    NotificationState, Platform, PlatformErrorDetails, SubscriptionId,
};

use crate::mapper::{properties, uuid};
use crate::model::BondRequestKind;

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
    Disconnecting,
}

pub(crate) struct Link {
    pub(crate) phase: LinkPhase,
    pub(crate) connect_command: CommandId,
    /// The framework address this link names. Bonding is addressed by it, not by the connection id.
    pub(crate) address: String,
    /// The operator's disconnect, while it is waiting for the framework's answer.
    pub(crate) disconnect_command: Option<CommandId>,
    pub(crate) topology: Option<Topology>,
    pub(crate) gatt_session: Option<GattSessionId>,
    /// The discovery this link is waiting for, if one is in flight.
    pub(crate) discovery: Option<CommandId>,
    pub(crate) queue: VecDeque<Io>,
    pub(crate) active: Option<Io>,
    pub(crate) watchdog: Option<Watchdog>,
    /// The subscriptions this link holds, by characteristic.
    pub(crate) subscriptions: HashMap<GattCharacteristicId, Subscription>,
    /// The ATT MTU the platform last reported; 23 is the BLE default before negotiation.
    pub(crate) mtu: u16,
}

/// One live subscription: the canonical id it was opened under and the attribute it watches.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Subscription {
    pub(crate) id: SubscriptionId,
    pub(crate) instance: i32,
}

impl Link {
    pub(crate) fn new(connect_command: CommandId, address: String) -> Self {
        Self {
            phase: LinkPhase::Connecting,
            connect_command,
            address,
            disconnect_command: None,
            topology: None,
            gatt_session: None,
            discovery: None,
            queue: VecDeque::new(),
            active: None,
            watchdog: None,
            subscriptions: HashMap::new(),
            mtu: 23,
        }
    }

    /// Whether the single per-link request slot is free.
    pub(crate) fn is_free(&self) -> bool {
        self.active.is_none() && self.watchdog.is_none()
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Watchdog {
    pub(crate) token: u64,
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
    /// Opening or closing one subscription: the client-characteristic-configuration write is the
    /// operation, because that is the exchange the peer acknowledges.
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
}

/// How the framework addresses one descriptor: its owning characteristic's instance id plus the
/// descriptor's index inside it (Android exposes no descriptor instance id).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DescriptorTarget {
    pub(crate) characteristic_instance: i32,
    pub(crate) descriptor_index: i32,
}

/// What a framework callback must name to complete exactly the active operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IoKey {
    Characteristic(i32),
    Descriptor(DescriptorTarget),
    /// RSSI and MTU answers name no attribute; the link itself is the only correlation.
    Link,
}

impl Io {
    pub(crate) fn command(&self) -> CommandId {
        match self {
            Self::Read { command, .. }
            | Self::Write { command, .. }
            | Self::ReadDescriptor { command, .. }
            | Self::WriteDescriptor { command, .. }
            | Self::Subscribe { command, .. }
            | Self::Rssi { command }
            | Self::Mtu { command, .. } => *command,
        }
    }

    pub(crate) fn key(&self) -> IoKey {
        match self {
            Self::Read { instance, .. } | Self::Write { instance, .. } => {
                IoKey::Characteristic(*instance)
            }
            Self::ReadDescriptor { target, .. }
            | Self::WriteDescriptor { target, .. }
            | Self::Subscribe { target, .. } => IoKey::Descriptor(*target),
            Self::Rssi { .. } | Self::Mtu { .. } => IoKey::Link,
        }
    }
}

/// Completes every operation the link still owns, because the link itself failed.
///
/// The active operation gets the real failure; queued ones get an abort, which is a different fact
/// — "this never started" — and never a success.
pub(crate) fn retire_io(
    link: &mut Link,
    active_error: &BleEventError,
    queued_error: &BleEventError,
    events: &mut Vec<BleEvent>,
) {
    if let Some(operation) = link.active.take() {
        events.push(BleEvent::CommandCompleted {
            command_id: operation.command(),
            error: Some(active_error.clone()),
        });
    }
    for operation in link.queue.drain(..) {
        events.push(BleEvent::CommandCompleted {
            command_id: operation.command(),
            error: Some(queued_error.clone()),
        });
    }
    if let Some(command) = link.discovery.take() {
        events.push(BleEvent::CommandCompleted {
            command_id: command,
            error: Some(active_error.clone()),
        });
    }
    // A link that owns no operation owns no subscription either. The local registration is
    // per-client, so releasing the client (or closing an unsubscribed peer) is what actually stops
    // delivery; this only keeps the bookkeeping from outliving the link.
    link.subscriptions.clear();
    link.watchdog = None;
}

// ---- failures ---------------------------------------------------------------------------------

/// A non-zero `BluetoothGatt` status as the canonical terminal.
///
/// These statuses are the ATT error codes for attribute operations (0x0d, 0x0e, …), so the ATT
/// code is the platform detail a log line can assert rather than prose.
pub(crate) fn gatt_error(status: i32) -> BleEventError {
    BleEventError {
        category: BleErrorCategory::Gatt,
        message: format!("BluetoothGatt status {status}"),
        platform_details: Some(Box::new(PlatformErrorDetails {
            platform: Platform::Android,
            code: Some(status.to_string()),
            name: None,
            message: None,
            status: Some(status),
            att_code: Some(status),
        })),
    }
}

/// The local terminal for an operation withdrawn before the framework ever saw it.
///
/// A cancellation is not a peer fault, so it carries its own category: the caller asked for this,
/// and every consumer above distinguishes it from a GATT error by that word alone.
pub(crate) fn cancelled_error() -> BleEventError {
    BleEventError {
        category: BleErrorCategory::Cancelled,
        message: "the Android GATT operation was withdrawn before dispatch".to_owned(),
        platform_details: None,
    }
}

fn aborted_error() -> BleEventError {
    BleEventError {
        category: BleErrorCategory::OperationAborted,
        message: "the Android link retired a queued operation".to_owned(),
        platform_details: None,
    }
}

fn exhausted_ids() -> BleEventError {
    BleEventError {
        category: BleErrorCategory::Internal,
        message: "the Android attribute id space is exhausted".to_owned(),
        platform_details: None,
    }
}

fn link_ended_error() -> BleEventError {
    BleEventError {
        category: BleErrorCategory::Connection,
        message: "the Android link ended".to_owned(),
        platform_details: None,
    }
}

// ---- operation lane ---------------------------------------------------------------------------

/// Starts the next queued operation on a link, if the lane is free.
pub(crate) fn drive_io(
    state: &mut crate::model::State,
    connection: u64,
    events: &mut Vec<BleEvent>,
) {
    loop {
        let next = {
            let Some(link) = state.links.get_mut(&connection) else {
                return;
            };
            if !link.is_free() {
                return;
            }
            match link.queue.pop_front() {
                Some(operation) => operation,
                None => return,
            }
        };
        let started = match &next {
            Io::Read { instance, .. } => {
                crate::jni_bridge::read_characteristic(connection, *instance)
            }
            Io::Write {
                instance,
                value,
                without_response,
                ..
            } => crate::jni_bridge::write_characteristic(
                connection,
                *instance,
                value,
                *without_response,
            ),
            Io::ReadDescriptor { target, .. } => crate::jni_bridge::read_descriptor(
                connection,
                target.characteristic_instance,
                target.descriptor_index,
            ),
            Io::WriteDescriptor { target, value, .. } => crate::jni_bridge::write_descriptor(
                connection,
                target.characteristic_instance,
                target.descriptor_index,
                value,
            ),
            // A subscription is two platform calls in one operation: the local registration, then
            // the configuration write the peer acknowledges. The write's callback is the terminal.
            Io::Subscribe {
                target,
                value,
                mode,
                ..
            } => crate::jni_bridge::set_characteristic_notification(
                connection,
                target.characteristic_instance,
                mode.is_some(),
            )
            .and_then(|()| {
                crate::jni_bridge::write_descriptor(
                    connection,
                    target.characteristic_instance,
                    target.descriptor_index,
                    value,
                )
            }),
            Io::Rssi { .. } => crate::jni_bridge::read_rssi(connection),
            Io::Mtu { request, .. } => crate::jni_bridge::request_mtu(connection, *request),
        };
        match started {
            Ok(()) => {
                if let Some(link) = state.links.get_mut(&connection) {
                    link.active = Some(next);
                }
                let _ = state.arm_watchdog(connection);
                return;
            }
            Err(error) => {
                // The framework refused to start it: report that operation and try the next one.
                events.push(BleEvent::CommandCompleted {
                    command_id: next.command(),
                    error: Some(error.into_event_error()),
                });
            }
        }
    }
}

/// Takes back a command that has not reached the framework, if it is still queued.
///
/// A queued operation has never been dispatched: no native call is outstanding and nothing
/// downstream can still answer for it, so withdrawing it is purely local and the terminal is a
/// cancellation this backend owns. An operation already at the framework — and a connect waiting
/// for its state change, and a discovery — is past that point: its callback is the only terminal,
/// so the honest answer is `NotCancellable` rather than a fabricated one.
pub(crate) fn cancel_queued(
    state: &mut crate::model::State,
    target: CommandId,
    events: &mut Vec<BleEvent>,
) -> CancelOutcome {
    if state
        .links
        .values()
        .any(|link| link.discovery == Some(target))
    {
        return CancelOutcome::NotCancellable;
    }
    for link in state.links.values() {
        if link
            .active
            .as_ref()
            .is_some_and(|operation| operation.command() == target)
            || link.connect_command == target
        {
            return CancelOutcome::NotCancellable;
        }
    }
    let withdrawal = state.links.iter().find_map(|(connection, link)| {
        link.queue
            .iter()
            .position(|operation| operation.command() == target)
            .map(|index| (*connection, index))
    });
    let Some((connection, index)) = withdrawal else {
        return CancelOutcome::NotInFlight;
    };
    if let Some(link) = state.links.get_mut(&connection) {
        link.queue.remove(index);
    }
    events.push(BleEvent::CommandCompleted {
        command_id: target,
        error: Some(cancelled_error()),
    });
    // The withdrawn operation was never the active head, so this usually dispatches nothing; a
    // lane that is free again for any other reason still moves rather than waiting for the next
    // submission.
    drive_io(state, connection, events);
    CancelOutcome::Requested
}

// ---- framework callbacks ----------------------------------------------------------------------

/// The framework's answer about one link.
pub(crate) fn on_connection_state(
    state: &mut crate::model::State,
    connection: u64,
    status: i32,
    new_state: i32,
    events: &mut Vec<BleEvent>,
) {
    let connection_id = ConnectionId { value: connection };
    let Some(link) = state.links.get_mut(&connection) else {
        return;
    };
    if new_state == STATE_CONNECTED {
        let failed = (status != GATT_SUCCESS).then(|| gatt_error(status));
        let command = link.connect_command;
        match failed {
            None => {
                link.phase = LinkPhase::Connected;
                events.push(BleEvent::ConnectionStateChanged {
                    command_id: Some(command),
                    connection_id,
                    result: ConnectionStateResult::Ok {
                        state: ConnectionState::Connected,
                    },
                });
                events.push(BleEvent::CommandCompleted {
                    command_id: command,
                    error: None,
                });
            }
            Some(error) => {
                let Some(mut link) = state.links.remove(&connection) else {
                    return;
                };
                retire_io(&mut link, &error, &aborted_error(), events);
                events.push(BleEvent::ConnectionStateChanged {
                    command_id: Some(command),
                    connection_id,
                    result: ConnectionStateResult::Err {
                        error: error.clone(),
                    },
                });
                events.push(BleEvent::CommandCompleted {
                    command_id: command,
                    error: Some(error),
                });
                let _ = crate::jni_bridge::close_gatt(connection);
            }
        }
        return;
    }
    if new_state != STATE_DISCONNECTED {
        return;
    }
    let failure = (status != GATT_SUCCESS).then(|| gatt_error(status));
    let Some(mut link) = state.links.remove(&connection) else {
        return;
    };
    let link_error = failure.clone().unwrap_or_else(link_ended_error);
    // Everything the link still owns is retired first: an operation cannot outlive its link.
    retire_io(&mut link, &link_error, &aborted_error(), events);
    let command = link.disconnect_command;
    events.push(BleEvent::ConnectionStateChanged {
        command_id: command,
        connection_id,
        result: match failure {
            Some(error) => ConnectionStateResult::Err { error },
            None => ConnectionStateResult::Ok {
                state: ConnectionState::Disconnected,
            },
        },
    });
    if let Some(command) = command {
        events.push(BleEvent::CommandCompleted {
            command_id: command,
            error: None,
        });
    }
    // A bond request cannot outlive the link it was made on: the platform's broadcast for this peer
    // may still arrive, and nothing would own it.
    if let Some(pending) = state.pending_bonds.remove(&link.address) {
        events.push(BleEvent::CommandCompleted {
            command_id: pending.command,
            error: Some(link_error.clone()),
        });
        if state.pending_bonds.is_empty() {
            crate::jni_bridge::unwatch_bonds();
        }
    }
    // The framework client is released here, after the canonical terminal, so a late callback has
    // nothing left to complete.
    let _ = crate::jni_bridge::close_gatt(connection);
}

/// The framework finished (or failed) one service discovery.
pub(crate) fn on_services_discovered(
    state: &mut crate::model::State,
    connection: u64,
    status: i32,
    events: &mut Vec<BleEvent>,
) {
    let Some(link) = state.links.get_mut(&connection) else {
        return;
    };
    let Some(command) = link.discovery.take() else {
        return;
    };
    state.cancel_watchdog(connection);
    if status != GATT_SUCCESS {
        events.push(BleEvent::CommandCompleted {
            command_id: command,
            error: Some(gatt_error(status)),
        });
        return;
    }
    match discover_topology(state, connection) {
        Ok((topology, database)) => {
            if let Some(link) = state.links.get_mut(&connection) {
                link.topology = Some(topology);
            }
            events.push(BleEvent::GattDiscovered {
                command_id: command,
                database,
            });
            events.push(BleEvent::CommandCompleted {
                command_id: command,
                error: None,
            });
        }
        Err(error) => events.push(BleEvent::CommandCompleted {
            command_id: command,
            error: Some(error),
        }),
    }
}

/// One characteristic read's callback.
pub(crate) fn on_characteristic_read(
    state: &mut crate::model::State,
    connection: u64,
    instance: i32,
    status: i32,
    value: Vec<u8>,
    events: &mut Vec<BleEvent>,
) {
    let Some(active) = take_active(state, connection, IoKey::Characteristic(instance)) else {
        return;
    };
    state.cancel_watchdog(connection);
    let (command, characteristic) = match active {
        Io::Read {
            command,
            characteristic,
            ..
        } => (command, characteristic),
        other => {
            push_unexpected(other, events);
            drive_io(state, connection, events);
            return;
        }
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
        Some(gatt_error(status))
    };
    events.push(BleEvent::CommandCompleted {
        command_id: command,
        error: terminal,
    });
    drive_io(state, connection, events);
}

/// One characteristic write's callback.
pub(crate) fn on_characteristic_write(
    state: &mut crate::model::State,
    connection: u64,
    instance: i32,
    status: i32,
    events: &mut Vec<BleEvent>,
) {
    let Some(active) = take_active(state, connection, IoKey::Characteristic(instance)) else {
        return;
    };
    state.cancel_watchdog(connection);
    let (command, characteristic) = match active {
        Io::Write {
            command,
            characteristic,
            ..
        } => (command, characteristic),
        other => {
            push_unexpected(other, events);
            drive_io(state, connection, events);
            return;
        }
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
        Some(gatt_error(status))
    };
    events.push(BleEvent::CommandCompleted {
        command_id: command,
        error: terminal,
    });
    drive_io(state, connection, events);
}

/// One descriptor read's callback.
pub(crate) fn on_descriptor_read(
    state: &mut crate::model::State,
    connection: u64,
    target: DescriptorTarget,
    status: i32,
    value: Vec<u8>,
    events: &mut Vec<BleEvent>,
) {
    let Some(active) = take_active(state, connection, IoKey::Descriptor(target)) else {
        return;
    };
    state.cancel_watchdog(connection);
    let (command, characteristic, descriptor) = match active {
        Io::ReadDescriptor {
            command,
            characteristic,
            descriptor,
            ..
        } => (command, characteristic, descriptor),
        other => {
            push_unexpected(other, events);
            drive_io(state, connection, events);
            return;
        }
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
        Some(gatt_error(status))
    };
    events.push(BleEvent::CommandCompleted {
        command_id: command,
        error: terminal,
    });
    drive_io(state, connection, events);
}

/// One descriptor write's callback: a plain descriptor write or a subscription's configuration
/// write. Both are ATT requests the peer acknowledges, and neither implies a read-back.
pub(crate) fn on_descriptor_write(
    state: &mut crate::model::State,
    connection: u64,
    target: DescriptorTarget,
    status: i32,
    events: &mut Vec<BleEvent>,
) {
    let Some(active) = take_active(state, connection, IoKey::Descriptor(target)) else {
        return;
    };
    state.cancel_watchdog(connection);
    match active {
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
                Some(gatt_error(status))
            };
            events.push(BleEvent::CommandCompleted {
                command_id: command,
                error: terminal,
            });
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
                // A refused configuration write leaves nothing subscribed: the local registration
                // is undone so the platform stops queueing values nothing owns, and the peer's
                // refusal stays the operation's own terminal.
                let _ = crate::jni_bridge::set_characteristic_notification(
                    connection,
                    target.characteristic_instance,
                    false,
                );
                if let Some(link) = state.links.get_mut(&connection) {
                    link.subscriptions.remove(&characteristic);
                }
                events.push(BleEvent::CommandCompleted {
                    command_id: command,
                    error: Some(gatt_error(status)),
                });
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
                events.push(BleEvent::CommandCompleted {
                    command_id: command,
                    error: None,
                });
            }
        }
        other => {
            push_unexpected(other, events);
        }
    }
    drive_io(state, connection, events);
}

/// The link's own RSSI answer.
pub(crate) fn on_rssi(
    state: &mut crate::model::State,
    connection: u64,
    rssi: i16,
    status: i32,
    events: &mut Vec<BleEvent>,
) {
    let Some(active) = take_active(state, connection, IoKey::Link) else {
        return;
    };
    state.cancel_watchdog(connection);
    let command = match active {
        Io::Rssi { command } => command,
        other => {
            push_unexpected(other, events);
            drive_io(state, connection, events);
            return;
        }
    };
    let terminal = if status == GATT_SUCCESS {
        events.push(BleEvent::RssiRead {
            command_id: command,
            connection_id: ConnectionId { value: connection },
            rssi,
        });
        None
    } else {
        Some(gatt_error(status))
    };
    events.push(BleEvent::CommandCompleted {
        command_id: command,
        error: terminal,
    });
    drive_io(state, connection, events);
}

/// The platform's MTU answer for an accepted negotiation request.
pub(crate) fn on_mtu(
    state: &mut crate::model::State,
    connection: u64,
    mtu: u16,
    status: i32,
    events: &mut Vec<BleEvent>,
) {
    let Some(active) = take_active(state, connection, IoKey::Link) else {
        return;
    };
    state.cancel_watchdog(connection);
    let command = match active {
        Io::Mtu { command, .. } => command,
        other => {
            push_unexpected(other, events);
            drive_io(state, connection, events);
            return;
        }
    };
    let terminal = if status == GATT_SUCCESS {
        if let Some(link) = state.links.get_mut(&connection) {
            link.mtu = mtu;
        }
        // The ATT payload is the MTU minus the three-byte notification/read header; Android
        // reports the same ceiling for both write types.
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
        Some(gatt_error(status))
    };
    events.push(BleEvent::CommandCompleted {
        command_id: command,
        error: terminal,
    });
    drive_io(state, connection, events);
}

/// A platform bond state change, forwarded by the seam's broadcast receiver.
///
/// The platform's report is the only terminal for a bond request: `Bonding` is intermediate, and a
/// create that ends without a bond is the peer's refusal rather than a success.
pub(crate) fn on_bond_state(
    state: &mut crate::model::State,
    address: &str,
    native_state: i32,
    events: &mut Vec<BleEvent>,
) {
    let Some(platform_state) = crate::mapper::bond_state(native_state) else {
        return;
    };
    // A bond change is published on a connection lane, so a peer with no live link has nowhere to
    // report it; the next inventory query still shows the platform's truth. The pending request's
    // own connection wins when it is still live — it is what the caller correlated with.
    let pending = state.pending_bonds.get(address).copied();
    let connection = pending
        .map(|pending| pending.connection)
        .filter(|id| state.links.contains_key(id))
        .or_else(|| {
            state
                .links
                .iter()
                .find(|(_, link)| link.address == address)
                .map(|(id, _)| *id)
        });
    let Some(connection) = connection else {
        return;
    };
    let connection_id = ConnectionId { value: connection };
    events.push(BleEvent::BondStateChanged {
        command_id: pending.map(|pending| pending.command),
        connection_id,
        state: platform_state,
    });
    let Some(pending) = pending else {
        return;
    };
    let (finished, error) = match (pending.kind, platform_state) {
        (_, BondState::Bonding) => (false, None),
        (BondRequestKind::Create, BondState::Bonded) => (true, None),
        (BondRequestKind::Remove, BondState::None) => (true, None),
        (BondRequestKind::Create, BondState::None) => (
            true,
            Some(crate::model::event_error(
                BleErrorCategory::Connection,
                "Android ended the bond attempt without a bond",
            )),
        ),
        // Still bonded after a removal request: the platform has not acted yet.
        (BondRequestKind::Remove, BondState::Bonded) => (false, None),
    };
    if !finished {
        return;
    }
    state.pending_bonds.remove(address);
    events.push(BleEvent::CommandCompleted {
        command_id: pending.command,
        error,
    });
    if state.pending_bonds.is_empty() {
        crate::jni_bridge::unwatch_bonds();
    }
}

/// A value the peer pushed on a subscribed characteristic. Unsolicited, so it carries no command.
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

/// Takes the active operation when the callback names it.
///
/// Android calls back exactly once per request, but a callback for a stale attribute (a previous
/// link's, or a different descriptor of the same characteristic) must never complete this one.
fn take_active(state: &mut crate::model::State, connection: u64, key: IoKey) -> Option<Io> {
    let link = state.links.get_mut(&connection)?;
    if link.active.as_ref()?.key() != key {
        return None;
    }
    link.active.take()
}

fn push_unexpected(operation: Io, events: &mut Vec<BleEvent>) {
    events.push(BleEvent::CommandCompleted {
        command_id: operation.command(),
        error: Some(BleEventError {
            category: BleErrorCategory::Internal,
            message: "the Android callback does not match the operation it must complete"
                .to_owned(),
            platform_details: None,
        }),
    });
}

// ---- topology -----------------------------------------------------------------------------------

/// What one discovery found, with the ids this backend allocated for it.
pub(crate) struct Topology {
    pub(crate) services: Vec<ServiceNode>,
}

pub(crate) struct ServiceNode {
    pub(crate) id: GattServiceId,
    pub(crate) uuid: String,
    pub(crate) primary: bool,
    pub(crate) characteristics: Vec<CharacteristicNode>,
}

pub(crate) struct CharacteristicNode {
    pub(crate) id: GattCharacteristicId,
    pub(crate) uuid: String,
    pub(crate) properties: CharacteristicProperties,
    /// The framework's own identity for this attribute, used for reads and writes.
    pub(crate) instance: i32,
    pub(crate) descriptors: Vec<DescriptorNode>,
}

pub(crate) struct DescriptorNode {
    pub(crate) id: GattDescriptorId,
    pub(crate) uuid: String,
}

impl Topology {
    pub(crate) fn characteristic(&self, id: GattCharacteristicId) -> Option<&CharacteristicNode> {
        self.services
            .iter()
            .flat_map(|service| service.characteristics.iter())
            .find(|characteristic| characteristic.id == id)
    }

    /// One descriptor with the addressing the framework needs: its characteristic's instance id and
    /// its own index inside that characteristic.
    pub(crate) fn descriptor(
        &self,
        characteristic: GattCharacteristicId,
        descriptor: GattDescriptorId,
    ) -> Option<(i32, i32, &DescriptorNode)> {
        let node = self.characteristic(characteristic)?;
        let index = node
            .descriptors
            .iter()
            .position(|value| value.id == descriptor)?;
        Some((
            node.instance,
            i32::try_from(index).unwrap_or(0),
            &node.descriptors[index],
        ))
    }

    /// The canonical snapshot of this discovery.
    pub(crate) fn database(
        &self,
        connection_id: ConnectionId,
        gatt_session_id: GattSessionId,
    ) -> GattDatabase {
        GattDatabase {
            connection_id,
            gatt_session_id,
            services: self
                .services
                .iter()
                .map(|service| GattService {
                    id: service.id,
                    uuid: uuid(&service.uuid),
                    primary: service.primary,
                    characteristics: service
                        .characteristics
                        .iter()
                        .map(|characteristic| GattCharacteristic {
                            id: characteristic.id,
                            uuid: uuid(&characteristic.uuid),
                            properties: characteristic.properties,
                            descriptors: characteristic
                                .descriptors
                                .iter()
                                .map(|descriptor| GattDescriptor {
                                    id: descriptor.id,
                                    uuid: uuid(&descriptor.uuid),
                                })
                                .collect(),
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

/// Pulls one discovery's topology and allocates its ids.
///
/// A failed pull is reported, never approximated: an empty topology would look like a peer with
/// no services and send the caller down a path that cannot work.
pub(crate) fn discover_topology(
    state: &mut crate::model::State,
    connection: u64,
) -> Result<(Topology, GattDatabase), BleEventError> {
    let failure = |error: crate::jni_bridge::BridgeError| error.into_event_error();
    let blob = crate::jni_bridge::topology(connection).map_err(failure)?;
    // The peer's table is the seam's answer, so a blob this backend cannot read is an internal
    // failure, never "the peer publishes no GATT": an empty table encodes as a complete zero.
    let raw = crate::mapper::topology(&blob).ok_or_else(|| {
        crate::model::event_error(
            BleErrorCategory::Internal,
            "the seam's topology blob is truncated",
        )
    })?;
    let mut topology = Topology {
        services: Vec::new(),
    };
    for service in &raw {
        let mut characteristics = Vec::new();
        for characteristic in &service.characteristics {
            let descriptors = characteristic
                .descriptors
                .iter()
                .map(|descriptor_uuid| {
                    Ok(DescriptorNode {
                        id: state.descriptor_id().ok_or_else(exhausted_ids)?,
                        uuid: descriptor_uuid.clone(),
                    })
                })
                .collect::<Result<Vec<_>, BleEventError>>()?;
            characteristics.push(CharacteristicNode {
                id: state.characteristic_id().ok_or_else(exhausted_ids)?,
                uuid: characteristic.uuid.clone(),
                properties: properties(i32::from(characteristic.properties)),
                instance: characteristic.instance,
                descriptors,
            });
        }
        topology.services.push(ServiceNode {
            id: state.service_id().ok_or_else(exhausted_ids)?,
            uuid: service.uuid.clone(),
            primary: service.primary,
            characteristics,
        });
    }
    let session = session_of(state, connection);
    let database = topology.database(ConnectionId { value: connection }, session);
    Ok((topology, database))
}

/// The mode a requested subscription resolves to, or why the peer cannot serve it.
///
/// Android writes the same three payloads the client-characteristic-configuration descriptor
/// defines, so a request the properties cannot honour is refused before anything is written — never
/// downgraded silently into the other mode.
pub(crate) fn select_notification_mode(
    request: NotificationModeRequest,
    properties: CharacteristicProperties,
) -> Result<NotificationMode, &'static str> {
    match request {
        NotificationModeRequest::PlatformDefault if properties.notifiable => {
            Ok(NotificationMode::Notification)
        }
        NotificationModeRequest::PlatformDefault if properties.indicatable => {
            Ok(NotificationMode::Indication)
        }
        NotificationModeRequest::PlatformDefault => {
            Err("characteristic supports neither notification nor indication")
        }
        NotificationModeRequest::RequireNotification if properties.notifiable => {
            Ok(NotificationMode::Notification)
        }
        NotificationModeRequest::RequireNotification => {
            Err("characteristic does not advertise the Notify property")
        }
        NotificationModeRequest::RequireIndication if properties.indicatable => {
            Ok(NotificationMode::Indication)
        }
        NotificationModeRequest::RequireIndication => {
            Err("characteristic does not advertise the Indicate property")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blehub_backend::notifications::is_client_configuration;

    /// A state with one link: `active` at the framework, `queued` waiting behind it.
    fn link_with(active: CommandId, queued: CommandId) -> crate::model::State {
        let mut link = Link::new(CommandId { value: 1 }, "AA:BB:CC:DD:EE:FF".to_owned());
        link.active = Some(Io::Rssi { command: active });
        link.queue.push_back(Io::Read {
            command: queued,
            characteristic: GattCharacteristicId { value: 5 },
            instance: 21,
        });
        let mut state = crate::model::State::default();
        state.links.insert(9, link);
        state
    }

    #[test]
    fn a_queued_operation_is_withdrawn_and_settles_as_cancelled() {
        let active = CommandId { value: 2 };
        let queued = CommandId { value: 3 };
        let mut state = link_with(active, queued);
        let mut events = Vec::new();
        assert_eq!(
            cancel_queued(&mut state, queued, &mut events),
            CancelOutcome::Requested
        );
        // Exactly one terminal, and it is the cancellation this call produced: no value, no GATT
        // error — a withdrawn operation never reached the peer.
        assert_eq!(events.len(), 1);
        let BleEvent::CommandCompleted { command_id, error } = &events[0] else {
            panic!("a withdrawal settles the command: {events:?}");
        };
        assert_eq!(*command_id, queued);
        assert_eq!(
            error.as_ref().map(|error| error.category),
            Some(BleErrorCategory::Cancelled)
        );
        // The native head was not touched, and the lane still owns it.
        let link = state.links.get(&9).expect("the link is still live");
        assert!(link.queue.is_empty());
        assert_eq!(link.active.as_ref().map(Io::command), Some(active));
    }

    #[test]
    fn an_operation_at_the_framework_is_not_cancellable() {
        let active = CommandId { value: 2 };
        let queued = CommandId { value: 3 };
        let mut state = link_with(active, queued);
        let mut events = Vec::new();
        // The framework's callback is the only terminal for a dispatched operation, so a cancel
        // must not manufacture one; the wait keeps waiting.
        assert_eq!(
            cancel_queued(&mut state, active, &mut events),
            CancelOutcome::NotCancellable
        );
        assert!(events.is_empty());
        assert_eq!(state.links[&9].queue.len(), 1);
    }

    #[test]
    fn an_unknown_command_is_not_in_flight() {
        let mut state = link_with(CommandId { value: 2 }, CommandId { value: 3 });
        let mut events = Vec::new();
        assert_eq!(
            cancel_queued(&mut state, CommandId { value: 77 }, &mut events),
            CancelOutcome::NotInFlight
        );
        assert!(events.is_empty());
        assert_eq!(state.links[&9].queue.len(), 1);
    }

    fn empty_properties() -> CharacteristicProperties {
        CharacteristicProperties {
            readable: false,
            writable_with_response: false,
            writable_without_response: false,
            notifiable: false,
            indicatable: false,
        }
    }

    #[test]
    fn a_gatt_status_keeps_its_att_code() {
        let error = gatt_error(0x0e);
        assert_eq!(error.category, BleErrorCategory::Gatt);
        let details = error.platform_details.expect("platform details");
        assert_eq!(details.att_code, Some(0x0e));
        assert_eq!(details.status, Some(0x0e));
    }

    #[test]
    fn only_the_client_configuration_descriptor_carries_a_subscription() {
        assert!(is_client_configuration(
            "00002902-0000-1000-8000-00805f9b34fb"
        ));
        // The seam reports lowercase, but a canonical short form must not be missed.
        assert!(is_client_configuration("2902"));
        assert!(!is_client_configuration(
            "00002901-0000-1000-8000-00805f9b34fb"
        ));
    }

    #[test]
    fn a_subscription_mode_is_never_downgraded() {
        let notifiable = CharacteristicProperties {
            notifiable: true,
            indicatable: false,
            ..empty_properties()
        };
        // An indication-only peer cannot serve a notification request.
        assert_eq!(
            select_notification_mode(NotificationModeRequest::RequireIndication, notifiable),
            Err("characteristic does not advertise the Indicate property")
        );
        // A peer that advertises both answers the default with notification, not indication.
        let both = CharacteristicProperties {
            notifiable: true,
            indicatable: true,
            ..empty_properties()
        };
        assert_eq!(
            select_notification_mode(NotificationModeRequest::PlatformDefault, both),
            Ok(NotificationMode::Notification)
        );
        // Neither property is a refusal, never an empty success.
        assert_eq!(
            select_notification_mode(NotificationModeRequest::PlatformDefault, empty_properties()),
            Err("characteristic supports neither notification nor indication")
        );
    }

    #[test]
    fn a_descriptor_is_addressed_through_its_characteristic() {
        let topology = Topology {
            services: vec![ServiceNode {
                id: GattServiceId { value: 1 },
                uuid: "fff00000-0000-4000-8000-000000000000".to_owned(),
                primary: true,
                characteristics: vec![CharacteristicNode {
                    id: GattCharacteristicId { value: 7 },
                    uuid: "fff20000-0000-4000-8000-000000000000".to_owned(),
                    properties: empty_properties(),
                    instance: 42,
                    descriptors: vec![
                        DescriptorNode {
                            id: GattDescriptorId { value: 9 },
                            uuid: "00002901-0000-1000-8000-00805f9b34fb".to_owned(),
                        },
                        DescriptorNode {
                            id: GattDescriptorId { value: 10 },
                            uuid: "00002902-0000-1000-8000-00805f9b34fb".to_owned(),
                        },
                    ],
                }],
            }],
        };
        let (instance, index, node) = topology
            .descriptor(
                GattCharacteristicId { value: 7 },
                GattDescriptorId { value: 10 },
            )
            .expect("the descriptor is discovered");
        assert_eq!(instance, 42);
        assert_eq!(index, 1);
        assert!(is_client_configuration(&node.uuid));
        // A descriptor id left over from another discovery addresses nothing.
        assert!(
            topology
                .descriptor(
                    GattCharacteristicId { value: 7 },
                    GattDescriptorId { value: 11 },
                )
                .is_none()
        );
    }
}
