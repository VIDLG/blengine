//! GATT discovery, characteristic/descriptor I/O, notification, link-parameter, and cache-refresh
//! command handlers on [`super::AndroidBackend`].

use bleng_backend_kit::notifications::{self, PendingAccess, is_client_configuration};
use bleng_backend_kit::{command_completed, invalid_state, not_supported};
use bleng_core::{
    BleEvent, CharacteristicProperties, CommandDispatchError, CommandId, DiscoverGattCommand,
    GattCharacteristicId, GattDescriptorId, GattSessionId, MtuCommand, NotificationAction,
    NotificationMode, PhyCommand, ReadCharacteristicCommand, ReadDescriptorCommand,
    ReadRssiCommand, RefreshGattCacheCommand, SetConnectionPriorityCommand,
    SetNotificationsCommand, WriteCharacteristicCommand, WriteDescriptorCommand, WriteType,
};

use crate::io::{Io, NativeAction, select_notification_mode};
use crate::jni_bridge::{self, BridgeError};
use crate::link::{ClientId, Link, LinkPhase, WatchdogKind};
use crate::mapper;
use crate::model::{Shared, State};
use crate::topology::{DescriptorTarget, Topology};

use super::{AndroidBackend, require_ready};

impl AndroidBackend {
    pub(super) fn discover_gatt(
        &self,
        command: DiscoverGattCommand,
    ) -> Result<(), CommandDispatchError> {
        let dispatch = self.shared.act(|state, _events| {
            require_ready(state)?;
            let Some(link) = state.links.get_mut(&command.connection_id.value) else {
                return Err(invalid_state(
                    "the Android connection id does not name a live link",
                ));
            };
            if link.phase != LinkPhase::Connected {
                return Err(invalid_state("the Android link is not connected"));
            }
            if link.refreshing_gatt.is_some() {
                return Err(invalid_state(
                    "an Android GATT cache refresh is in flight on this link",
                ));
            }
            if link.discovery_blocks_io() {
                return Err(invalid_state("a GATT discovery is pending on this link"));
            }
            if !link.subscriptions.is_empty() {
                return Err(invalid_state(
                    "disable active Android subscriptions before rediscovering GATT",
                ));
            }
            if link.io.has_pending() || link.orphans.has_io() {
                return Err(invalid_state(
                    "Android GATT discovery cannot replace a database while I/O is pending",
                ));
            }
            let dispatched = link.notification_work.is_empty();
            // Keep the previous `gatt_session` and `topology` intact until discovery succeeds.
            // If local `ClearNotification` cleanup is still draining (e.g. immediately after
            // `GattInvalidated`), defer JNI `discoverServices()` until cleanup completes.
            link.pending_discovery = Some(if dispatched {
                crate::link::PendingDiscovery::dispatched(
                    command.command_id,
                    command.gatt_session_id,
                )
            } else {
                crate::link::PendingDiscovery::waiting_for_cleanup(
                    command.command_id,
                    command.gatt_session_id,
                )
            });
            let client = link.client;
            let _ = state.arm_watchdog(command.connection_id.value, WatchdogKind::Discovery);
            Ok(dispatched.then_some(client))
        })?;
        if let Some(client) = dispatch
            && let Err(error) = jni_bridge::discover_services(client)
        {
            let actions = self.shared.act(|state, events| {
                crate::link::on_discovery_dispatch_failed(
                    state,
                    command.connection_id.value,
                    client,
                    command.command_id,
                    error.into_event_error(),
                    events,
                )
            });
            jni_bridge::execute_actions(&self.shared, &actions);
        }
        Ok(())
    }

    pub(super) fn read_characteristic(
        &self,
        command: ReadCharacteristicCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            let (instance, _properties) = resolve_characteristic(
                state,
                command.connection_id.value,
                command.gatt_session_id,
                command.characteristic_id,
                "read characteristic",
            )?;
            enqueue_io(
                state,
                command.connection_id.value,
                Io::Read {
                    command: command.command_id,
                    characteristic: command.characteristic_id,
                    instance,
                },
            )
        })?;
        jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        Ok(())
    }

    pub(super) fn write_characteristic(
        &self,
        command: WriteCharacteristicCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            let (instance, properties) = resolve_characteristic(
                state,
                command.connection_id.value,
                command.gatt_session_id,
                command.characteristic_id,
                "write characteristic",
            )?;
            notifications::validate_write_type(command.write_type, properties)?;
            enqueue_io(
                state,
                command.connection_id.value,
                Io::Write {
                    command: command.command_id,
                    characteristic: command.characteristic_id,
                    instance,
                    value: command.value,
                    without_response: matches!(command.write_type, WriteType::WithoutResponse),
                },
            )
        })?;
        jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        Ok(())
    }

    pub(super) fn read_descriptor(
        &self,
        command: ReadDescriptorCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            let (target, _uuid) = resolve_descriptor_target(
                state,
                command.connection_id.value,
                command.gatt_session_id,
                command.characteristic_id,
                command.descriptor_id,
                "read descriptor",
            )?;
            enqueue_io(
                state,
                command.connection_id.value,
                Io::ReadDescriptor {
                    command: command.command_id,
                    characteristic: command.characteristic_id,
                    descriptor: command.descriptor_id,
                    target,
                },
            )
        })?;
        jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        Ok(())
    }

    pub(super) fn write_descriptor(
        &self,
        command: WriteDescriptorCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            let (target, uuid) = resolve_descriptor_target(
                state,
                command.connection_id.value,
                command.gatt_session_id,
                command.characteristic_id,
                command.descriptor_id,
                "write descriptor",
            )?;
            if is_client_configuration(&uuid) {
                return Err(not_supported(
                    "Android configures a client characteristic configuration descriptor through a subscription; use set_notifications instead of a direct descriptor write",
                ));
            }
            enqueue_io(
                state,
                command.connection_id.value,
                Io::WriteDescriptor {
                    command: command.command_id,
                    characteristic: command.characteristic_id,
                    descriptor: command.descriptor_id,
                    target,
                    value: command.value,
                },
            )
        })?;
        jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        Ok(())
    }

    pub(super) fn set_notifications(
        &self,
        command: SetNotificationsCommand,
    ) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            let (link, topology) = require_session_topology(
                state,
                command.connection_id.value,
                command.gatt_session_id,
                "set notifications",
            )?;
            let Some(characteristic) = topology.characteristic(command.characteristic_id) else {
                return Err(invalid_state(
                    "the characteristic id is not part of this GATT session",
                ));
            };
            notifications::validate_subscription(
                &command,
                link.subscriptions.iter().map(|(&id, route)| (id, route.id)),
                pending_access(link),
            )?;
            let Some(index) = characteristic
                .descriptors
                .iter()
                .position(|descriptor| is_client_configuration(&descriptor.uuid))
            else {
                return Err(not_supported(
                    "the characteristic has no client characteristic configuration descriptor",
                ));
            };
            let descriptor_index = i32::try_from(index).map_err(|_| {
                invalid_state("the descriptor index overflows Android's 32-bit range")
            })?;
            let target = DescriptorTarget {
                characteristic_instance: characteristic.instance,
                descriptor_index,
            };
            let properties = characteristic.properties;
            let (mode, value) = match command.action {
                NotificationAction::Disable => (None, vec![0x00, 0x00]),
                NotificationAction::Enable { mode: requested } => {
                    let mode =
                        select_notification_mode(requested, properties).map_err(not_supported)?;
                    let value = match mode {
                        NotificationMode::Notification => vec![0x01, 0x00],
                        NotificationMode::Indication => vec![0x02, 0x00],
                    };
                    (Some(mode), value)
                }
            };
            enqueue_io(
                state,
                command.connection_id.value,
                Io::Subscribe {
                    command: command.command_id,
                    subscription: command.subscription_id,
                    characteristic: command.characteristic_id,
                    target,
                    mode,
                    value,
                },
            )
        })?;
        jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        Ok(())
    }

    pub(super) fn read_rssi(&self, command: ReadRssiCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            let _ = require_connected(state, command.connection_id.value, "read rssi")?;
            enqueue_io(
                state,
                command.connection_id.value,
                Io::Rssi {
                    command: command.command_id,
                },
            )
        })?;
        jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        Ok(())
    }

    pub(super) fn mtu(&self, command: MtuCommand) -> Result<(), CommandDispatchError> {
        let queued = self.shared.act(|state, events| {
            require_ready(state)?;
            let mtu = {
                let link = state
                    .links
                    .get(&command.connection_id.value)
                    .ok_or_else(|| {
                        invalid_state("the Android connection id does not name a live link")
                    })?;
                if link.phase != LinkPhase::Connected {
                    return Err(invalid_state("the Android link is not connected"));
                }
                link.mtu
            };
            let Some(request) = command.request else {
                let payload = mtu.saturating_sub(3);
                events.push(BleEvent::MtuRead {
                    command_id: command.command_id,
                    connection_id: command.connection_id,
                    info: bleng_core::MtuInfo {
                        mtu: Some(mtu),
                        maximum_write_with_response: Some(payload),
                        maximum_write_without_response: Some(payload),
                    },
                });
                events.push(command_completed(command.command_id, None));
                return Ok(false);
            };
            enqueue_io(
                state,
                command.connection_id.value,
                Io::Mtu {
                    command: command.command_id,
                    request,
                },
            )?;
            Ok(true)
        })?;
        if queued {
            jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        }
        Ok(())
    }

    pub(super) fn phy(&self, command: PhyCommand) -> Result<(), CommandDispatchError> {
        self.shared.act(|state, _events| {
            require_ready(state)?;
            let _ = require_connected(state, command.connection_id.value, "phy")?;
            let op = match command.request {
                None => Io::ReadPhy {
                    command: command.command_id,
                },
                Some(pref) => Io::SetPreferredPhy {
                    command: command.command_id,
                    tx_mask: mapper::phy_mask(pref.tx),
                    rx_mask: mapper::phy_mask(pref.rx),
                    phy_options: mapper::coded_phy_option(pref.coded_option),
                },
            };
            enqueue_io(state, command.connection_id.value, op)
        })?;
        jni_bridge::drive_io_loop(&self.shared, command.connection_id.value);
        Ok(())
    }

    pub(super) fn set_connection_priority(
        &self,
        command: SetConnectionPriorityCommand,
    ) -> Result<(), CommandDispatchError> {
        let client = self.shared.act(|state, _events| {
            require_ready(state)?;
            let Some(link) = state.links.get_mut(&command.connection_id.value) else {
                return Err(invalid_state(
                    "the Android connection id does not name a live link",
                ));
            };
            if link.phase != LinkPhase::Connected {
                return Err(invalid_state(
                    "the Android link is not connected for connection priority",
                ));
            }
            if link.pending_priority.is_some() {
                return Err(invalid_state(
                    "an Android connection priority request is already in flight on this link",
                ));
            }
            link.pending_priority = Some(command.command_id);
            Ok(link.client)
        })?;
        let priority = match command.priority {
            bleng_core::ConnectionPriority::Balanced => 0,
            bleng_core::ConnectionPriority::High => 1,
            bleng_core::ConnectionPriority::LowPower => 2,
        };
        let terminal = jni_bridge::request_connection_priority(client, priority)
            .err()
            .map(BridgeError::into_event_error);
        self.shared.act(|state, events| {
            let Some(link) = state.links.get_mut(&command.connection_id.value) else {
                return;
            };
            // Link retirement settles the command itself; a late JNI result must not emit a
            // second terminal or report success after the link is gone.
            if link.settle_priority(client, command.command_id) {
                events.push(command_completed(command.command_id, terminal));
            }
        });
        Ok(())
    }

    pub(super) fn refresh_gatt_cache(
        &self,
        command: RefreshGattCacheCommand,
    ) -> Result<(), CommandDispatchError> {
        struct RefreshGuard<'a> {
            shared: &'a Shared,
            connection: u64,
            client: ClientId,
            command: CommandId,
            active: bool,
        }
        impl Drop for RefreshGuard<'_> {
            fn drop(&mut self) {
                if self.active {
                    let drive = self.shared.act(|state, _events| {
                        let Some(link) = state.links.get_mut(&self.connection) else {
                            return false;
                        };
                        if !link.settle_refresh(self.client, self.command) {
                            return false;
                        }
                        link.phase == LinkPhase::Connected && link.has_undispatched_work()
                    });
                    if drive {
                        jni_bridge::drive_io_loop(self.shared, self.connection);
                    }
                }
            }
        }
        let client = self.shared.act(|state, _events| {
            require_ready(state)?;
            let Some(link) = state.links.get_mut(&command.connection_id.value) else {
                return Err(invalid_state(
                    "the Android connection id does not name a live link",
                ));
            };
            if link.phase != LinkPhase::Connected {
                return Err(invalid_state(
                    "the Android link is not connected for GATT cache refresh",
                ));
            }
            if link.refreshing_gatt.is_some() {
                return Err(invalid_state(
                    "an Android GATT cache refresh is already in flight on this link",
                ));
            }
            link.refreshing_gatt = Some(command.command_id);
            Ok(link.client)
        })?;
        let mut guard = RefreshGuard {
            shared: &self.shared,
            connection: command.connection_id.value,
            client,
            command: command.command_id,
            active: true,
        };
        let terminal = jni_bridge::refresh_gatt(client)
            .err()
            .map(BridgeError::into_event_error);
        let actions = self.shared.act(|state, events| {
            guard.active = false;
            let settled = state
                .links
                .get_mut(&command.connection_id.value)
                .is_some_and(|link| link.settle_refresh(client, command.command_id));
            if !settled {
                return Vec::new();
            }
            let actions = if terminal.is_none() {
                crate::link::on_gatt_cache_refreshed(
                    state,
                    command.connection_id.value,
                    client,
                    events,
                )
            } else if state
                .links
                .get(&command.connection_id.value)
                .is_some_and(|link| {
                    link.phase == LinkPhase::Connected && link.has_undispatched_work()
                })
            {
                vec![NativeAction::DriveIo(command.connection_id.value)]
            } else {
                Vec::new()
            };
            events.push(command_completed(command.command_id, terminal));
            actions
        });
        jni_bridge::execute_actions(&self.shared, &actions);
        Ok(())
    }
}

fn pending_access(link: &Link) -> impl Iterator<Item = PendingAccess> {
    link.io.pending().filter_map(|op| match op {
        Io::Read { characteristic, .. } => Some(PendingAccess::Read(*characteristic)),
        Io::Subscribe {
            characteristic,
            subscription,
            ..
        } => Some(PendingAccess::Transition(*characteristic, *subscription)),
        _ => None,
    })
}

pub(super) fn enqueue_io(
    state: &mut State,
    connection: u64,
    operation: Io,
) -> Result<(), CommandDispatchError> {
    let link = state
        .links
        .get_mut(&connection)
        .ok_or_else(|| invalid_state("the Android connection id does not name a live link"))?;
    if link.phase != LinkPhase::Connected {
        return Err(invalid_state("the Android link is not connected"));
    }
    if link.orphans.is_busy() {
        return Err(invalid_state(
            "the Android link is draining a native callback",
        ));
    }
    // Link-level work can wait in the FIFO. Discovery and cache refresh fence session-bound I/O.
    if (link.pending_discovery.is_some() || link.refreshing_gatt.is_some())
        && operation.is_session_bound()
    {
        return Err(invalid_state(if link.refreshing_gatt.is_some() {
            "an Android GATT cache refresh is in flight on this link"
        } else {
            "a GATT discovery is pending on this link"
        }));
    }
    if let Io::Read { characteristic, .. } = &operation {
        notifications::validate_read(
            state.value_callbacks,
            *characteristic,
            link.subscriptions.contains_key(characteristic),
            pending_access(link),
        )?;
    }
    link.io.try_push_back(operation)
}

/// Validates that `connection` is connected, unfenced, and currently owns `gatt_session`,
/// returning its link and committed GATT topology.
fn require_session_topology<'a>(
    state: &'a State,
    connection: u64,
    gatt_session: GattSessionId,
    operation: &str,
) -> Result<(&'a Link, &'a Topology), CommandDispatchError> {
    let Some(link) = state.links.get(&connection) else {
        return Err(invalid_state(
            "the Android connection id does not name a live link",
        ));
    };
    if link.phase != LinkPhase::Connected {
        return Err(invalid_state("the Android link is not connected"));
    }
    if link.refreshing_gatt.is_some() {
        return Err(invalid_state(
            "an Android GATT cache refresh is in flight on this link",
        ));
    }
    if link.discovery_blocks_io() {
        return Err(invalid_state("a GATT discovery is pending on this link"));
    }
    if link.gatt_session != Some(gatt_session) {
        return Err(invalid_state(&format!(
            "the GATT session is not the current one for {operation}"
        )));
    }
    let Some(topology) = link.topology.as_ref() else {
        return Err(invalid_state(&format!(
            "GATT was not discovered for {operation}"
        )));
    };
    Ok((link, topology))
}

pub(crate) fn resolve_characteristic(
    state: &State,
    connection: u64,
    gatt_session: GattSessionId,
    characteristic: GattCharacteristicId,
    operation: &str,
) -> Result<(i32, CharacteristicProperties), CommandDispatchError> {
    let (_, topology) = require_session_topology(state, connection, gatt_session, operation)?;
    let Some(node) = topology.characteristic(characteristic) else {
        return Err(invalid_state(&format!(
            "the characteristic was not discovered for {operation}"
        )));
    };
    Ok((node.instance, node.properties))
}

fn resolve_descriptor_target(
    state: &State,
    connection: u64,
    gatt_session: GattSessionId,
    characteristic: GattCharacteristicId,
    descriptor: GattDescriptorId,
    operation: &str,
) -> Result<(DescriptorTarget, String), CommandDispatchError> {
    let (_, topology) = require_session_topology(state, connection, gatt_session, operation)?;
    let Some((instance, index, node)) = topology.descriptor(characteristic, descriptor) else {
        return Err(invalid_state(&format!(
            "the descriptor was not discovered for {operation}"
        )));
    };
    Ok((
        DescriptorTarget {
            characteristic_instance: instance,
            descriptor_index: index,
        },
        node.uuid.clone(),
    ))
}

fn require_connected(
    state: &State,
    connection: u64,
    operation: &str,
) -> Result<ClientId, CommandDispatchError> {
    let Some(link) = state.links.get(&connection) else {
        return Err(invalid_state(
            "the Android connection id does not name a live link",
        ));
    };
    if link.phase != LinkPhase::Connected {
        return Err(invalid_state(&format!(
            "the Android link is not connected for {operation}"
        )));
    }
    Ok(link.client)
}
