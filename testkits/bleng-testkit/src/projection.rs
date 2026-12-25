use std::collections::{HashMap, HashSet};

use bleng_core::{
    BleEvent, BleEventError, CommandDispatchError, CommandId, ConnectionId, ConnectionState,
    ConnectionStateResult, GattCharacteristicId, GattSessionId, NotificationState, ScanSessionId,
    SubscriptionId,
};

use crate::{
    RecordedCommand,
    conformance::{command_event, command_matches_event},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventDisposition {
    Accepted,
    Duplicate,
    Stale,
    Orphan,
    Late,
    ContractViolation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectedCommandOutcome {
    DispatchRejected(CommandDispatchError),
    Succeeded,
    Failed(BleEventError),
    TimedOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct SubscriptionScope {
    connection_id: ConnectionId,
    gatt_session_id: GattSessionId,
    subscription_id: SubscriptionId,
    characteristic_id: GattCharacteristicId,
}

struct RegisteredCommand {
    command: RecordedCommand,
    discovery_superseded: bool,
}

#[derive(Default)]
pub struct ReferenceProjection {
    pending: HashSet<CommandId>,
    commands: HashMap<CommandId, RegisteredCommand>,
    outcomes: HashMap<CommandId, ProjectedCommandOutcome>,
    active_scans: HashSet<ScanSessionId>,
    active_connections: HashSet<ConnectionId>,
    active_gatt_sessions: HashSet<(ConnectionId, GattSessionId)>,
    active_subscriptions: HashSet<SubscriptionScope>,
}

impl ReferenceProjection {
    pub fn register_command(&mut self, command_id: CommandId) -> bool {
        !self.outcomes.contains_key(&command_id) && self.pending.insert(command_id)
    }

    pub fn register(&mut self, command: RecordedCommand) -> bool {
        let command_id = command.command_id();
        if !self.register_command(command_id) {
            return false;
        }
        self.commands.insert(
            command_id,
            RegisteredCommand {
                command,
                discovery_superseded: false,
            },
        );
        true
    }

    pub fn dispatch_rejected(
        &mut self,
        command_id: CommandId,
        error: CommandDispatchError,
    ) -> bool {
        if !self.pending.remove(&command_id) {
            return false;
        }
        self.outcomes
            .insert(command_id, ProjectedCommandOutcome::DispatchRejected(error));
        true
    }

    pub fn apply(&mut self, event: &BleEvent) -> EventDisposition {
        if let BleEvent::CommandCompleted { command_id, error } = event {
            return self.apply_terminal(*command_id, error);
        }

        if let Some((command_id, _)) = command_event(event) {
            if let Some(outcome) = self.outcomes.get(&command_id) {
                return match outcome {
                    ProjectedCommandOutcome::TimedOut => EventDisposition::Late,
                    ProjectedCommandOutcome::DispatchRejected(_) => {
                        EventDisposition::ContractViolation
                    }
                    ProjectedCommandOutcome::Succeeded | ProjectedCommandOutcome::Failed(_) => {
                        EventDisposition::Duplicate
                    }
                };
            }
            if !self.pending.contains(&command_id) {
                return EventDisposition::Orphan;
            }
            if let Some(record) = self.commands.get(&command_id) {
                if !command_matches_event(&record.command, event) {
                    return EventDisposition::ContractViolation;
                }
                if record.discovery_superseded {
                    return EventDisposition::Stale;
                }
            }
            if self.command_domain_is_stale(event) {
                return EventDisposition::Stale;
            }
            self.apply_domain_state(event);
            return EventDisposition::Accepted;
        }

        self.apply_passive_event(event)
    }

    pub fn timeout(&mut self, command_id: CommandId) -> bool {
        if !self.pending.remove(&command_id) {
            return false;
        }
        self.outcomes
            .insert(command_id, ProjectedCommandOutcome::TimedOut);
        true
    }

    pub fn activate_scan(&mut self, scan_session_id: ScanSessionId) {
        self.active_scans.insert(scan_session_id);
    }

    pub fn invalidate_scan(&mut self, scan_session_id: ScanSessionId) {
        self.active_scans.remove(&scan_session_id);
    }

    pub fn activate_connection(&mut self, connection_id: ConnectionId) {
        self.active_connections.insert(connection_id);
    }

    pub fn invalidate_connection(&mut self, connection_id: ConnectionId) {
        self.active_connections.remove(&connection_id);
        self.active_gatt_sessions
            .retain(|(candidate, _)| *candidate != connection_id);
        self.active_subscriptions
            .retain(|scope| scope.connection_id != connection_id);
    }

    pub fn activate_gatt_session(
        &mut self,
        connection_id: ConnectionId,
        gatt_session_id: GattSessionId,
    ) {
        // A published session supersedes already-registered discovery intents,
        // not discoveries registered later to replace this session.
        for record in self.commands.values_mut() {
            if let RecordedCommand::DiscoverGatt(command) = &record.command
                && command.connection_id == connection_id
                && command.gatt_session_id != gatt_session_id
            {
                record.discovery_superseded = true;
            }
        }
        self.active_gatt_sessions
            .retain(|(candidate, _)| *candidate != connection_id);
        self.active_subscriptions
            .retain(|scope| scope.connection_id != connection_id);
        self.active_gatt_sessions
            .insert((connection_id, gatt_session_id));
    }

    pub fn invalidate_gatt_session(
        &mut self,
        connection_id: ConnectionId,
        gatt_session_id: GattSessionId,
    ) {
        self.active_gatt_sessions
            .remove(&(connection_id, gatt_session_id));
        self.active_subscriptions.retain(|scope| {
            scope.connection_id != connection_id || scope.gatt_session_id != gatt_session_id
        });
    }

    pub fn activate_subscription(
        &mut self,
        connection_id: ConnectionId,
        gatt_session_id: GattSessionId,
        subscription_id: SubscriptionId,
        characteristic_id: GattCharacteristicId,
    ) {
        self.active_subscriptions.insert(SubscriptionScope {
            connection_id,
            gatt_session_id,
            subscription_id,
            characteristic_id,
        });
    }

    pub fn invalidate_subscription(
        &mut self,
        connection_id: ConnectionId,
        gatt_session_id: GattSessionId,
        subscription_id: SubscriptionId,
        characteristic_id: GattCharacteristicId,
    ) {
        self.active_subscriptions.remove(&SubscriptionScope {
            connection_id,
            gatt_session_id,
            subscription_id,
            characteristic_id,
        });
    }

    pub fn is_pending(&self, command_id: CommandId) -> bool {
        self.pending.contains(&command_id)
    }

    pub fn outcome(&self, command_id: CommandId) -> Option<ProjectedCommandOutcome> {
        self.outcomes.get(&command_id).cloned()
    }

    fn apply_terminal(
        &mut self,
        command_id: CommandId,
        error: &Option<BleEventError>,
    ) -> EventDisposition {
        if let Some(outcome) = self.outcomes.get(&command_id) {
            return match outcome {
                ProjectedCommandOutcome::TimedOut => EventDisposition::Late,
                ProjectedCommandOutcome::DispatchRejected(_) => EventDisposition::ContractViolation,
                ProjectedCommandOutcome::Succeeded | ProjectedCommandOutcome::Failed(_) => {
                    EventDisposition::Duplicate
                }
            };
        }
        if !self.pending.remove(&command_id) {
            return EventDisposition::Orphan;
        }
        let outcome = match error {
            Some(error) => ProjectedCommandOutcome::Failed(error.clone()),
            None => ProjectedCommandOutcome::Succeeded,
        };
        self.outcomes.insert(command_id, outcome);
        if error.is_none()
            && let Some(RecordedCommand::RefreshGattCache(command)) =
                self.commands.get(&command_id).map(|record| &record.command)
        {
            let connection_id = command.connection_id;
            self.active_gatt_sessions
                .retain(|(candidate, _)| *candidate != connection_id);
            self.active_subscriptions
                .retain(|scope| scope.connection_id != connection_id);
        }
        EventDisposition::Accepted
    }

    fn command_domain_is_stale(&self, event: &BleEvent) -> bool {
        match event {
            BleEvent::GattDiscovered { database, .. } => {
                !self.active_connections.contains(&database.connection_id)
            }
            BleEvent::CharacteristicRead {
                connection_id,
                gatt_session_id,
                ..
            }
            | BleEvent::CharacteristicWritten {
                connection_id,
                gatt_session_id,
                ..
            }
            | BleEvent::DescriptorRead {
                connection_id,
                gatt_session_id,
                ..
            }
            | BleEvent::DescriptorWritten {
                connection_id,
                gatt_session_id,
                ..
            }
            | BleEvent::NotificationStateChanged {
                connection_id,
                gatt_session_id,
                ..
            } => !self
                .active_gatt_sessions
                .contains(&(*connection_id, *gatt_session_id)),
            BleEvent::RssiRead { connection_id, .. }
            | BleEvent::MtuRead { connection_id, .. }
            | BleEvent::PhyRead { connection_id, .. } => {
                !self.active_connections.contains(connection_id)
            }
            _ => false,
        }
    }

    fn apply_domain_state(&mut self, event: &BleEvent) {
        match event {
            BleEvent::ScanStarted { scan_id, .. } => self.activate_scan(*scan_id),
            BleEvent::ScanStopped { scan_id, .. } => self.invalidate_scan(*scan_id),
            BleEvent::ConnectionStateChanged {
                connection_id,
                result:
                    ConnectionStateResult::Ok {
                        state: ConnectionState::Connected,
                    },
                ..
            } => self.activate_connection(*connection_id),
            BleEvent::ConnectionStateChanged {
                connection_id,
                result:
                    ConnectionStateResult::Ok {
                        state: ConnectionState::Disconnected,
                    }
                    | ConnectionStateResult::Err { .. },
                ..
            } => self.invalidate_connection(*connection_id),
            BleEvent::GattDiscovered { database, .. } => {
                self.activate_gatt_session(database.connection_id, database.gatt_session_id);
            }
            BleEvent::NotificationStateChanged {
                connection_id,
                gatt_session_id,
                subscription_id,
                characteristic_id,
                state: NotificationState::Enabled { .. },
                ..
            } => self.activate_subscription(
                *connection_id,
                *gatt_session_id,
                *subscription_id,
                *characteristic_id,
            ),
            BleEvent::NotificationStateChanged {
                connection_id,
                gatt_session_id,
                subscription_id,
                characteristic_id,
                state: NotificationState::Disabled,
                ..
            } => self.invalidate_subscription(
                *connection_id,
                *gatt_session_id,
                *subscription_id,
                *characteristic_id,
            ),
            _ => {}
        }
    }

    fn apply_passive_event(&mut self, event: &BleEvent) -> EventDisposition {
        match event {
            BleEvent::AdvertisementObserved { advertisement } => {
                if self.active_scans.contains(&advertisement.scan_session_id) {
                    EventDisposition::Accepted
                } else {
                    EventDisposition::Stale
                }
            }
            BleEvent::ScanStopped { scan_id, .. } => {
                if self.active_scans.remove(scan_id) {
                    EventDisposition::Accepted
                } else {
                    EventDisposition::Stale
                }
            }
            BleEvent::ConnectionStateChanged {
                command_id: None,
                connection_id,
                result,
            } => {
                if !self.active_connections.contains(connection_id) {
                    return EventDisposition::Stale;
                }
                if matches!(
                    result,
                    ConnectionStateResult::Ok {
                        state: ConnectionState::Disconnected
                    } | ConnectionStateResult::Err { .. }
                ) {
                    self.invalidate_connection(*connection_id);
                }
                EventDisposition::Accepted
            }
            BleEvent::GattInvalidated {
                connection_id,
                gatt_session_id,
            } => {
                if self
                    .active_gatt_sessions
                    .contains(&(*connection_id, *gatt_session_id))
                {
                    self.invalidate_gatt_session(*connection_id, *gatt_session_id);
                    EventDisposition::Accepted
                } else {
                    EventDisposition::Stale
                }
            }
            BleEvent::BondStateChanged {
                command_id: None,
                connection_id,
                ..
            } => {
                if self.active_connections.contains(connection_id) {
                    EventDisposition::Accepted
                } else {
                    EventDisposition::Stale
                }
            }
            BleEvent::NotificationReceived {
                connection_id,
                gatt_session_id,
                subscription_id,
                characteristic_id,
                ..
            } => {
                let scope = SubscriptionScope {
                    connection_id: *connection_id,
                    gatt_session_id: *gatt_session_id,
                    subscription_id: *subscription_id,
                    characteristic_id: *characteristic_id,
                };
                if self.active_subscriptions.contains(&scope) {
                    EventDisposition::Accepted
                } else {
                    EventDisposition::Stale
                }
            }
            BleEvent::AdapterSnapshotChanged {
                command_id: None, ..
            }
            | BleEvent::CompanionPresenceChanged { .. }
            | BleEvent::BackendError { .. } => EventDisposition::Accepted,
            _ => EventDisposition::Orphan,
        }
    }
}

#[cfg(test)]
#[path = "projection_tests.rs"]
mod tests;
