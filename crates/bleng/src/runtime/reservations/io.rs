//! Unified connection-local reservations for one-shot link and GATT I/O commands.
//!
//! All nine connection-scoped one-shot commands (RSSI, MTU, priority, cache refresh, bond,
//! characteristic read/write, descriptor read/write) share a single lifecycle: a unique
//! `CommandId`, `CommandProgress` dispatch/terminal tracking, optional domain-event evidence,
//! and connection-loss correlation. Storing them in one `HashMap<CommandId, IoSlot>` eliminates
//! nine parallel maps and nine duplicated dispatch/buffer/retire/result loops.

use std::collections::HashMap;

use bleng_core::{
    BleEvent, BondState, CommandDispatchError, CommandId, ConnectionId, GattCharacteristicId,
    GattDescriptorId, GattSessionId, MtuInfo, PhyInfo,
};

use crate::waiter::{WaiterOutcome, WaiterSuccess};

use super::{
    BufferedEventDisposition, CommandProgress, DispatchAction, DispatchResolution,
    is_connection_lost,
};

#[derive(Clone, Copy, Debug)]
pub(in crate::runtime) enum IoKind {
    Rssi,
    Mtu,
    MtuSnapshot,
    Phy,
    Priority,
    Refresh,
    Bond(BondState),
    Read {
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
    },
    Write {
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
    },
    DescriptorRead {
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
        descriptor_id: GattDescriptorId,
    },
    DescriptorWrite {
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
        descriptor_id: GattDescriptorId,
    },
}

impl IoKind {
    /// Android's `BluetoothDevice.removeBond()` tears down the ACL link (HCI status 22) before
    /// broadcasting `ACTION_BOND_STATE_CHANGED (BOND_NONE)`. Bond removal must therefore survive
    /// connection loss and wait for its authoritative bond-state/terminal completion.
    pub(in crate::runtime) const fn survives_disconnect(self) -> bool {
        matches!(self, Self::Bond(target) if crate::runtime::bond_survives_disconnect(target))
    }
}

enum IoSpec {
    Rssi {
        value: Option<i16>,
    },
    Mtu {
        snapshot: bool,
        value: Option<MtuInfo>,
    },
    Phy {
        value: Option<PhyInfo>,
    },
    Priority,
    Refresh,
    Bond {
        success_state: BondState,
        value: Option<BondState>,
    },
    Read {
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
        value: Option<Vec<u8>>,
    },
    Write {
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
        written: bool,
    },
    DescriptorRead {
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
        descriptor_id: GattDescriptorId,
        value: Option<Vec<u8>>,
    },
    DescriptorWrite {
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
        descriptor_id: GattDescriptorId,
        written: bool,
    },
}

struct IoSlot {
    progress: CommandProgress,
    spec: IoSpec,
}

impl IoSlot {
    fn new(command_id: CommandId, spec: IoSpec) -> Self {
        Self {
            progress: CommandProgress::new(command_id),
            spec,
        }
    }

    // After dispatch, Apple and Android MTU snapshots and Android priority receipts
    // own no native I/O queue entry. Keep the barrier during cancellation reconciliation.
    fn blocks_discovery(&self) -> bool {
        self.progress.is_cancellation_requested()
            || !matches!(
                self.spec,
                IoSpec::Mtu { snapshot: true, .. } | IoSpec::Priority
            )
    }

    fn has_evidence(&self) -> bool {
        match &self.spec {
            IoSpec::Rssi { value } => value.is_some(),
            IoSpec::Mtu { value, .. } => value.is_some(),
            IoSpec::Phy { value } => value.is_some(),
            IoSpec::Priority | IoSpec::Refresh => true,
            IoSpec::Bond { value, .. } => value.is_some(),
            IoSpec::Read { value, .. } | IoSpec::DescriptorRead { value, .. } => value.is_some(),
            IoSpec::Write { written, .. } | IoSpec::DescriptorWrite { written, .. } => *written,
        }
    }

    fn matches_domain(&self, event: &BleEvent, expected: ConnectionId) -> bool {
        match (&self.spec, event) {
            (
                IoSpec::Rssi { .. },
                BleEvent::RssiRead {
                    command_id,
                    connection_id,
                    ..
                },
            )
            | (
                IoSpec::Mtu { .. },
                BleEvent::MtuRead {
                    command_id,
                    connection_id,
                    ..
                },
            )
            | (
                IoSpec::Phy { .. },
                BleEvent::PhyRead {
                    command_id,
                    connection_id,
                    ..
                },
            ) => self.progress.owns_command(*command_id) && expected == *connection_id,
            (
                IoSpec::Bond { .. },
                BleEvent::BondStateChanged {
                    command_id,
                    connection_id,
                    ..
                },
            ) => {
                command_id.is_some_and(|cid| self.progress.owns_command(cid))
                    && expected == *connection_id
            }
            (
                IoSpec::Read {
                    session_id,
                    characteristic_id,
                    ..
                },
                BleEvent::CharacteristicRead {
                    command_id,
                    connection_id,
                    gatt_session_id,
                    characteristic_id: event_char,
                    ..
                },
            )
            | (
                IoSpec::Write {
                    session_id,
                    characteristic_id,
                    ..
                },
                BleEvent::CharacteristicWritten {
                    command_id,
                    connection_id,
                    gatt_session_id,
                    characteristic_id: event_char,
                },
            ) => {
                self.progress.owns_command(*command_id)
                    && *session_id == *gatt_session_id
                    && *characteristic_id == *event_char
                    && expected == *connection_id
            }
            (
                IoSpec::DescriptorRead {
                    session_id,
                    characteristic_id,
                    descriptor_id,
                    ..
                },
                BleEvent::DescriptorRead {
                    command_id,
                    connection_id,
                    gatt_session_id,
                    characteristic_id: event_char,
                    descriptor_id: event_desc,
                    ..
                },
            )
            | (
                IoSpec::DescriptorWrite {
                    session_id,
                    characteristic_id,
                    descriptor_id,
                    ..
                },
                BleEvent::DescriptorWritten {
                    command_id,
                    connection_id,
                    gatt_session_id,
                    characteristic_id: event_char,
                    descriptor_id: event_desc,
                },
            ) => {
                self.progress.owns_command(*command_id)
                    && *session_id == *gatt_session_id
                    && *characteristic_id == *event_char
                    && *descriptor_id == *event_desc
                    && expected == *connection_id
            }
            _ => false,
        }
    }

    fn matches_related_event(&self, event: &BleEvent, expected: ConnectionId) -> bool {
        match event {
            BleEvent::CommandCompleted { command_id, .. } => {
                self.progress.owns_command(*command_id)
            }
            BleEvent::GattInvalidated {
                connection_id,
                gatt_session_id,
            } => {
                expected == *connection_id
                    && match &self.spec {
                        IoSpec::Read { session_id, .. }
                        | IoSpec::Write { session_id, .. }
                        | IoSpec::DescriptorRead { session_id, .. }
                        | IoSpec::DescriptorWrite { session_id, .. } => {
                            *session_id == *gatt_session_id
                        }
                        IoSpec::Refresh => true,
                        IoSpec::Rssi { .. }
                        | IoSpec::Mtu { .. }
                        | IoSpec::Phy { .. }
                        | IoSpec::Priority
                        | IoSpec::Bond { .. } => false,
                    }
            }
            _ if self.matches_domain(event, expected) => true,
            _ => is_connection_lost(event, expected),
        }
    }

    fn should_buffer_event(&self, event: &BleEvent, expected: ConnectionId) -> bool {
        self.progress.is_awaiting_dispatch_result() && self.matches_related_event(event, expected)
    }

    fn record_event(&mut self, event: &BleEvent, expected: ConnectionId) {
        if !self.matches_domain(event, expected) {
            return;
        }
        match (&mut self.spec, event) {
            (IoSpec::Rssi { value }, BleEvent::RssiRead { rssi, .. }) if value.is_none() => {
                *value = Some(*rssi);
            }
            (IoSpec::Mtu { value, .. }, BleEvent::MtuRead { info, .. }) if value.is_none() => {
                *value = Some(*info);
            }
            (IoSpec::Phy { value }, BleEvent::PhyRead { info, .. }) if value.is_none() => {
                *value = Some(*info);
            }
            (
                IoSpec::Bond {
                    success_state,
                    value,
                },
                BleEvent::BondStateChanged { state, .. },
            ) if value.is_none() && *state == *success_state => {
                *value = Some(*state);
            }
            (IoSpec::Read { value, .. }, BleEvent::CharacteristicRead { value: payload, .. })
                if value.is_none() =>
            {
                *value = Some(payload.clone());
            }
            (IoSpec::Write { written, .. }, BleEvent::CharacteristicWritten { .. }) => {
                *written = true;
            }
            (
                IoSpec::DescriptorRead { value, .. },
                BleEvent::DescriptorRead { value: payload, .. },
            ) if value.is_none() => {
                *value = Some(payload.clone());
            }
            (IoSpec::DescriptorWrite { written, .. }, BleEvent::DescriptorWritten { .. }) => {
                *written = true;
            }
            _ => {}
        }
    }

    fn waiter_result(&self, connection_id: ConnectionId) -> Option<WaiterOutcome> {
        if let Err(error) = self.progress.terminal_result()? {
            return Some(Err(error));
        }
        let success = match &self.spec {
            IoSpec::Rssi { value } => WaiterSuccess::RssiRead(connection_id, (*value)?),
            IoSpec::Mtu { value, .. } => WaiterSuccess::MtuRead(connection_id, (*value)?),
            IoSpec::Phy { value } => WaiterSuccess::PhyRead(connection_id, (*value)?),
            IoSpec::Priority => WaiterSuccess::ConnectionPriorityAccepted(connection_id),
            IoSpec::Refresh => WaiterSuccess::GattCacheRefreshed(connection_id),
            IoSpec::Bond { value, .. } => WaiterSuccess::BondState(connection_id, (*value)?),
            IoSpec::Read {
                session_id,
                characteristic_id,
                value,
            } => WaiterSuccess::CharacteristicRead {
                connection_id,
                gatt_session_id: *session_id,
                characteristic_id: *characteristic_id,
                value: value.clone()?,
            },
            IoSpec::Write {
                session_id,
                characteristic_id,
                written,
            } => {
                if !*written {
                    return None;
                }
                WaiterSuccess::CharacteristicWritten(connection_id, *session_id, *characteristic_id)
            }
            IoSpec::DescriptorRead {
                session_id,
                characteristic_id,
                descriptor_id,
                value,
            } => WaiterSuccess::DescriptorRead {
                connection_id,
                gatt_session_id: *session_id,
                characteristic_id: *characteristic_id,
                descriptor_id: *descriptor_id,
                value: value.clone()?,
            },
            IoSpec::DescriptorWrite {
                session_id,
                characteristic_id,
                descriptor_id,
                written,
            } => {
                if !*written {
                    return None;
                }
                WaiterSuccess::DescriptorWritten {
                    connection_id,
                    gatt_session_id: *session_id,
                    characteristic_id: *characteristic_id,
                    descriptor_id: *descriptor_id,
                }
            }
        };
        Some(Ok(success))
    }

    fn is_retirable(&self) -> bool {
        self.progress.is_complete(self.has_evidence())
    }

    fn survives_disconnect(&self) -> bool {
        matches!(
            self.spec,
            IoSpec::Bond { success_state, .. } if crate::runtime::bond_survives_disconnect(success_state)
        )
    }
}

#[derive(Default)]
pub(super) struct IoReservations {
    slots: HashMap<CommandId, IoSlot>,
}

impl IoReservations {
    pub(super) fn reserve(&mut self, command_id: CommandId, kind: IoKind) {
        let spec = match kind {
            IoKind::Rssi => IoSpec::Rssi { value: None },
            IoKind::Mtu | IoKind::MtuSnapshot => IoSpec::Mtu {
                snapshot: matches!(kind, IoKind::MtuSnapshot),
                value: None,
            },
            IoKind::Phy => IoSpec::Phy { value: None },
            IoKind::Priority => IoSpec::Priority,
            IoKind::Refresh => IoSpec::Refresh,
            IoKind::Bond(success_state) => IoSpec::Bond {
                success_state,
                value: None,
            },
            IoKind::Read {
                session_id,
                characteristic_id,
            } => IoSpec::Read {
                session_id,
                characteristic_id,
                value: None,
            },
            IoKind::Write {
                session_id,
                characteristic_id,
            } => IoSpec::Write {
                session_id,
                characteristic_id,
                written: false,
            },
            IoKind::DescriptorRead {
                session_id,
                characteristic_id,
                descriptor_id,
            } => IoSpec::DescriptorRead {
                session_id,
                characteristic_id,
                descriptor_id,
                value: None,
            },
            IoKind::DescriptorWrite {
                session_id,
                characteristic_id,
                descriptor_id,
            } => IoSpec::DescriptorWrite {
                session_id,
                characteristic_id,
                descriptor_id,
                written: false,
            },
        };
        self.slots.insert(command_id, IoSlot::new(command_id, spec));
    }

    pub(super) fn len(&self) -> usize {
        self.slots.len()
    }

    pub(super) fn has_discovery_blocker(&self) -> bool {
        self.slots.values().any(IoSlot::blocks_discovery)
    }

    pub(super) fn has_pending_refresh(&self) -> bool {
        self.slots
            .values()
            .any(|slot| matches!(slot.spec, IoSpec::Refresh))
    }

    pub(super) fn has_pending_read(&self, target: GattCharacteristicId) -> bool {
        self.slots.values().any(|slot| {
            matches!(slot.spec, IoSpec::Read { characteristic_id, .. } if characteristic_id == target)
        })
    }

    pub(super) fn progress_for_cmd(&self, command_id: CommandId) -> Option<&CommandProgress> {
        self.slots.get(&command_id).map(|slot| &slot.progress)
    }

    pub(super) fn progress_for_cmd_mut(
        &mut self,
        command_id: CommandId,
    ) -> Option<&mut CommandProgress> {
        self.slots
            .get_mut(&command_id)
            .map(|slot| &mut slot.progress)
    }

    pub(super) fn resolve_dispatch(
        &mut self,
        command_id: CommandId,
        result: &Result<(), CommandDispatchError>,
        classify_rejection: impl Fn(&BleEvent) -> BufferedEventDisposition,
    ) -> Option<DispatchResolution> {
        let slot = self.slots.get_mut(&command_id)?;
        if result.is_ok() {
            return Some(slot.progress.resolve_accepted_dispatch());
        }
        let resolution = slot
            .progress
            .resolve_rejected_dispatch(DispatchAction::NoAction, classify_rejection);
        self.slots.remove(&command_id);
        Some(resolution)
    }

    pub(super) fn pending_progress_for_event_mut(
        &mut self,
        event: &BleEvent,
        connection_id: ConnectionId,
    ) -> Option<&mut CommandProgress> {
        let slot = match event {
            BleEvent::ConnectionStateChanged { .. } | BleEvent::GattInvalidated { .. } => self
                .slots
                .values_mut()
                .find(|slot| slot.should_buffer_event(event, connection_id)),
            _ => self
                .slots
                .get_mut(&event.command_id()?)
                .filter(|slot| slot.should_buffer_event(event, connection_id)),
        };
        slot.map(|slot| &mut slot.progress)
    }

    pub(super) fn pending_dispatch_progress_mut(&mut self) -> Option<&mut CommandProgress> {
        self.slots
            .values_mut()
            .find(|slot| slot.progress.is_awaiting_dispatch_result())
            .map(|slot| &mut slot.progress)
    }

    pub(super) fn record_event(&mut self, event: &BleEvent, connection_id: ConnectionId) {
        if let Some(command_id) = event.command_id()
            && let Some(slot) = self.slots.get_mut(&command_id)
        {
            slot.record_event(event, connection_id);
        }
    }

    pub(super) fn retire_completed(&mut self) -> (Vec<CommandId>, bool) {
        let mut retired = Vec::new();
        let mut gatt_cache_refreshed = false;
        self.slots.retain(|command_id, slot| {
            let keep = !slot.is_retirable();
            if !keep {
                slot.progress.confirm_completed();
                if matches!(slot.spec, IoSpec::Refresh) && slot.progress.has_successful_terminal() {
                    gatt_cache_refreshed = true;
                }
                retired.push(*command_id);
            }
            keep
        });
        (retired, gatt_cache_refreshed)
    }

    pub(super) fn waiter_result(
        &self,
        command_id: CommandId,
        connection_id: ConnectionId,
    ) -> Option<WaiterOutcome> {
        self.slots
            .get(&command_id)
            .and_then(|slot| slot.waiter_result(connection_id))
    }

    pub(super) fn progresses(&self) -> impl Iterator<Item = &CommandProgress> {
        self.slots.values().map(|slot| &slot.progress)
    }

    pub(super) fn survives_disconnect(&self, command_id: CommandId) -> bool {
        self.slots
            .get(&command_id)
            .is_some_and(IoSlot::survives_disconnect)
    }

    pub(super) fn has_pending_bond_removal(&self) -> bool {
        self.slots
            .values()
            .any(|slot| slot.survives_disconnect() && !slot.is_retirable())
    }
}
