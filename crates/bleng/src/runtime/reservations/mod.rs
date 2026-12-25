//! Reservation data model shared by command admission and event reconciliation.
//!
//! These actor-confined values record dispatch acknowledgements and correlated
//! native evidence. They own neither runtime lifecycle, caller waiters, executors,
//! nor foreign cleanup. Their shared completion bit is observation only; the actor
//! remains the sole authority for evidence, retirement, and caller delivery.

use bleng_core::{
    BleEvent, BleEventError, CommandDispatchError, CommandId, ConnectionId, ConnectionState,
    ConnectionStateResult, GattCharacteristicId, GattDescriptorId, GattSessionId,
    NotificationModeRequest, PeripheralId, ScanSessionId, SubscriptionId,
};

use crate::{
    runtime::shared::CompletionObserver,
    waiter::{WaiterError, WaiterOutcome},
};

use super::{CommandDirectory, CommandRoute, TopLevelKind};

mod cancellation;
mod command_progress;
mod connection;
mod connections;
mod disconnect;
mod event_buffer;
mod gatt;
mod initialization;
mod io;
mod publication;
mod scan;
mod subscription;
mod subscriptions;
mod top_level;

#[cfg(test)]
pub(in crate::runtime) mod tests;

pub(super) use cancellation::{CancellationDecision, CancellationStart};
use command_progress::{BufferedEventDisposition, CommandProgress};
pub(super) use command_progress::{DispatchAction, DispatchResolution, ReconciliationFault};
pub(super) use connections::ConnectionReservations;
pub(super) use initialization::InitializationState;
pub(super) use io::IoKind;
pub(super) use publication::{DeferredStartAction, PublicationDecision};
use publication::{PublicationGate, PublicationRelease, ScopedPublication};
pub(super) use scan::ScanState;
pub(super) use top_level::TopLevelReservations;

pub(super) use bleng_core::GattAccess;

/// The command directory and four actor-owned reservation roots.
#[derive(Default)]
pub(super) struct ReservationCoordinator {
    commands: CommandDirectory,
    initialization: InitializationState,
    top_level: TopLevelReservations,
    scan: ScanState,
    connections: ConnectionReservations,
}

#[derive(Clone, Copy)]
enum PublicationTarget {
    Publish,
    Scan,
    Connection(ConnectionId),
    Command(CommandId),
}

impl ReservationCoordinator {
    delegate::delegate! {
        to self.commands {
            #[call(insert)]
            pub(super) fn register_command(&mut self, command_id: CommandId, route: CommandRoute);
            #[call(set_completion)]
            fn set_command_completion(
                &mut self,
                command_id: CommandId,
                completion: CompletionObserver,
            );
            #[call(completion)]
            pub(super) fn command_completion(
                &self,
                command_id: CommandId,
            ) -> Option<CompletionObserver>;
            #[call(remove_many)]
            pub(super) fn remove_commands(&mut self, command_ids: impl IntoIterator<Item = CommandId>);
        }

        to self.initialization {
            pub(super) fn require_initialized(&self) -> Result<(), WaiterError>;
            pub(super) fn require_not_started(&self) -> Result<(), WaiterError>;
            pub(super) fn reserve_initialize(&mut self, command_id: CommandId);
        }

        to self.top_level {
            #[call(require_available)]
            pub(super) fn require_top_level_available(&self, kind: TopLevelKind) -> Result<(), WaiterError>;
            #[call(reserve)]
            pub(super) fn reserve_top_level(&mut self, kind: TopLevelKind, command_id: CommandId);
        }

        to self.connections {
            #[call(is_awaiting_dispatch_result)]
            pub(super) fn connection_awaits_dispatch(&self, connection_id: ConnectionId) -> bool;
            pub(super) fn is_foreign_disconnect(&self, event: &BleEvent) -> bool;
            pub(super) fn accepted_command_ids(&self, connection_id: ConnectionId) -> Vec<CommandId>;
            pub(super) fn disconnect_command(&self, connection_id: ConnectionId) -> Option<CommandId>;
            pub(super) fn matches_disconnect_command(
                &self,
                connection_id: ConnectionId,
                command_id: CommandId,
            ) -> bool;
            pub(super) fn survives_disconnect(
                &self,
                connection_id: ConnectionId,
                command_id: CommandId,
            ) -> bool;
            pub(super) fn require_peripheral_available(&self, peripheral_id: PeripheralId) -> Result<(), WaiterError>;
            pub(super) fn validate_disconnect(&self, connection_id: ConnectionId) -> Result<PeripheralId, WaiterError>;
            pub(super) fn validate_gatt_discovery(&self, connection_id: ConnectionId) -> Result<PeripheralId, WaiterError>;
            pub(super) fn validate_connection_io(&self, connection_id: ConnectionId) -> Result<PeripheralId, WaiterError>;
            pub(super) fn validate_descriptor_access(
                &self,
                connection_id: ConnectionId,
                session_id: GattSessionId,
                characteristic_id: GattCharacteristicId,
                descriptor_id: GattDescriptorId,
            ) -> Result<PeripheralId, WaiterError>;
            pub(super) fn validate_gatt_access(
                &self,
                connection_id: ConnectionId,
                session_id: GattSessionId,
                characteristic_id: GattCharacteristicId,
                access: GattAccess,
            ) -> Result<PeripheralId, WaiterError>;
            pub(super) fn validate_notification_enable(
                &self,
                connection_id: ConnectionId,
                session_id: GattSessionId,
                characteristic_id: GattCharacteristicId,
            ) -> Result<PeripheralId, WaiterError>;
            pub(super) fn validate_notification_disable(
                &self,
                connection_id: ConnectionId,
                session_id: GattSessionId,
                subscription_id: SubscriptionId,
            ) -> Result<(PeripheralId, GattCharacteristicId), WaiterError>;
            pub(super) fn reserve_connection(
                &mut self,
                peripheral_id: PeripheralId,
                command_id: CommandId,
                connection_id: ConnectionId,
            );
            pub(super) fn reserve_disconnect(&mut self, peripheral_id: PeripheralId, command_id: CommandId) -> CommandId;
            pub(super) fn reserve_gatt_discovery(
                &mut self,
                peripheral_id: PeripheralId,
                command_id: CommandId,
                session_id: GattSessionId,
                validity: Option<tokio_util::sync::DropGuard>,
            );
            pub(super) fn reserve_io(
                &mut self,
                peripheral_id: PeripheralId,
                command_id: CommandId,
                kind: IoKind,
            );
            pub(super) fn reserve_notification_enable(
                &mut self,
                peripheral_id: PeripheralId,
                command_id: CommandId,
                subscription_id: SubscriptionId,
                session_id: GattSessionId,
                characteristic_id: GattCharacteristicId,
                mode: NotificationModeRequest,
            );
            pub(super) fn reserve_notification_disable(
                &mut self,
                peripheral_id: PeripheralId,
                command_id: CommandId,
                subscription_id: SubscriptionId,
            );
        }

        to self.scan {
            pub(super) fn stop_command(&self) -> Option<CommandId>;
            pub(super) fn require_scan_available(&self) -> Result<(), WaiterError>;
            pub(super) fn validate_scan_stop(&self, session_id: ScanSessionId) -> Result<(), WaiterError>;
            pub(super) fn reserve_scan_start(&mut self, command_id: CommandId, session_id: ScanSessionId);
            pub(super) fn reserve_scan_stop(&mut self, command_id: CommandId);
        }
    }

    pub(super) fn disconnect_connection(
        &self,
        command_id: CommandId,
    ) -> Option<(ConnectionId, CommandId)> {
        let CommandRoute::Connection { connection_id } = self.commands.route(command_id)? else {
            return None;
        };
        if self.disconnect_command(connection_id) != Some(command_id) {
            return None;
        }
        let connect_cmd = self.connections.connect_command_for_conn(connection_id)?;
        Some((connection_id, connect_cmd))
    }

    fn progress(&self, command_id: CommandId) -> Option<&CommandProgress> {
        match self.commands.route(command_id)? {
            CommandRoute::Initialization => self.initialization.progress(command_id),
            CommandRoute::TopLevel(kind) => self.top_level.progress(kind, command_id),
            CommandRoute::ScanStart | CommandRoute::ScanStop => {
                self.scan.progress_for_cmd(command_id)
            }
            CommandRoute::Connection { connection_id } => self
                .connections
                .progress_for_conn(connection_id, command_id),
        }
    }

    fn progress_mut(&mut self, command_id: CommandId) -> Option<&mut CommandProgress> {
        match self.commands.route(command_id)? {
            CommandRoute::Initialization => self.initialization.progress_mut(command_id),
            CommandRoute::TopLevel(kind) => self.top_level.progress_mut(kind, command_id),
            CommandRoute::ScanStart | CommandRoute::ScanStop => {
                self.scan.progress_for_cmd_mut(command_id)
            }
            CommandRoute::Connection { connection_id } => self
                .connections
                .progress_for_conn_mut(connection_id, command_id),
        }
    }

    pub(super) fn completion_observer(&self, command_id: CommandId) -> Option<CompletionObserver> {
        self.progress(command_id)
            .map(CommandProgress::completion_observer)
    }

    pub(super) fn attach_completion_observer(
        &mut self,
        command_id: CommandId,
    ) -> CompletionObserver {
        let completion = self
            .completion_observer(command_id)
            .expect("reserved progress");
        self.set_command_completion(command_id, completion.clone());
        completion
    }

    pub(super) fn request_cancellation(
        &mut self,
        command_id: CommandId,
    ) -> Option<CancellationDecision> {
        let route = self.commands.route(command_id)?;
        match route {
            CommandRoute::Initialization => Some(CancellationDecision::NotCancellable),
            CommandRoute::TopLevel(kind) => self.top_level.request_cancellation(kind, command_id),
            CommandRoute::ScanStart | CommandRoute::ScanStop => {
                self.scan.request_cancellation(command_id)
            }
            CommandRoute::Connection { connection_id } => self
                .connections
                .request_cancellation_for_conn(connection_id, command_id),
        }
    }

    pub(super) fn try_claim_cancellation_dispatch(&mut self, command_id: CommandId) -> bool {
        self.progress_mut(command_id)
            .is_some_and(CommandProgress::try_claim_cancellation_dispatch)
    }

    pub(super) fn try_clear_cancellation(&mut self, command_id: CommandId) -> bool {
        let Some(progress) = self.progress_mut(command_id) else {
            return false;
        };
        progress.clear_cancellation();
        true
    }

    pub(super) fn is_cancellation_requested(&self, command_id: CommandId) -> bool {
        self.progress(command_id)
            .is_some_and(CommandProgress::is_cancellation_requested)
    }

    pub(super) fn defer_start_action_if_needed(
        &mut self,
        command_id: CommandId,
        action: DeferredStartAction,
    ) -> Result<(), DeferredStartAction> {
        match self.commands.route(command_id) {
            Some(CommandRoute::ScanStart | CommandRoute::ScanStop) => {
                self.scan.defer_start_action_if_deferred(action)
            }
            Some(CommandRoute::Connection { connection_id }) => self
                .connections
                .defer_start_action_if_deferred_for_conn(connection_id, action),
            _ => Err(action),
        }
    }

    fn take_cancellation_public_events(
        &mut self,
        command_id: CommandId,
    ) -> (Vec<BleEvent>, Vec<DeferredStartAction>) {
        let Some(route) = self.commands.route(command_id) else {
            return (Vec::new(), Vec::new());
        };
        match route {
            CommandRoute::ScanStart | CommandRoute::ScanStop => {
                self.scan.take_cancellation_public_events(command_id)
            }
            CommandRoute::Connection { connection_id } => self
                .connections
                .take_cancellation_public_events_for_conn(connection_id, command_id),
            CommandRoute::Initialization | CommandRoute::TopLevel(_) => (Vec::new(), Vec::new()),
        }
    }

    pub(super) fn resolve_cancellation_and_release_public_events(
        &mut self,
        command_id: CommandId,
        result: Result<bleng_core::CancelOutcome, WaiterError>,
    ) -> (Vec<BleEvent>, Vec<DeferredStartAction>) {
        if let Some(progress) = self.progress_mut(command_id) {
            progress.resolve_cancellation(result);
        }
        self.take_cancellation_public_events(command_id)
    }

    fn route_for_event(&self, event: &BleEvent) -> Option<CommandRoute> {
        event
            .command_id()
            .and_then(|command_id| self.commands.route(command_id))
    }

    fn publication_target(&self, event: &BleEvent) -> PublicationTarget {
        match event {
            BleEvent::AdapterSnapshotChanged { .. } => return PublicationTarget::Publish,
            BleEvent::ScanStarted { .. }
            | BleEvent::AdvertisementObserved { .. }
            | BleEvent::ScanStopped { .. } => return PublicationTarget::Scan,
            BleEvent::ConnectionStateChanged { connection_id, .. }
            | BleEvent::NotificationStateChanged {
                connection_id,
                state: bleng_core::NotificationState::Disabled,
                ..
            } => {
                return PublicationTarget::Connection(*connection_id);
            }
            _ => {}
        }
        match self.route_for_event(event) {
            Some(CommandRoute::Connection { connection_id }) => {
                PublicationTarget::Connection(connection_id)
            }
            Some(CommandRoute::ScanStart | CommandRoute::ScanStop) => PublicationTarget::Scan,
            Some(CommandRoute::Initialization | CommandRoute::TopLevel(_)) => {
                PublicationTarget::Publish
            }
            None => match event {
                BleEvent::ScanStarted { .. }
                | BleEvent::AdvertisementObserved { .. }
                | BleEvent::ScanStopped { .. } => PublicationTarget::Scan,
                BleEvent::ConnectionStateChanged { connection_id, .. }
                | BleEvent::CharacteristicRead { connection_id, .. }
                | BleEvent::CharacteristicWritten { connection_id, .. }
                | BleEvent::DescriptorRead { connection_id, .. }
                | BleEvent::DescriptorWritten { connection_id, .. }
                | BleEvent::NotificationStateChanged { connection_id, .. }
                | BleEvent::NotificationReceived { connection_id, .. }
                | BleEvent::RssiRead { connection_id, .. }
                | BleEvent::BondStateChanged { connection_id, .. }
                | BleEvent::MtuRead { connection_id, .. }
                | BleEvent::PhyRead { connection_id, .. }
                | BleEvent::GattInvalidated { connection_id, .. } => {
                    PublicationTarget::Connection(*connection_id)
                }
                BleEvent::GattDiscovered { database, .. } => {
                    PublicationTarget::Connection(database.connection_id)
                }
                BleEvent::CommandCompleted { command_id, .. } => {
                    PublicationTarget::Command(*command_id)
                }
                BleEvent::AdapterSnapshotChanged { .. }
                | BleEvent::DevicesListed { .. }
                | BleEvent::PlatformPeerAdopted { .. }
                | BleEvent::CompanionPresenceChanged { .. }
                | BleEvent::BackendError { .. } => PublicationTarget::Publish,
            },
        }
    }

    pub(super) fn decide_publication(
        &mut self,
        event: &BleEvent,
    ) -> Result<PublicationDecision, ReconciliationFault> {
        match self.publication_target(event) {
            PublicationTarget::Publish => Ok(PublicationDecision::Publish),
            PublicationTarget::Scan => self.scan.decide_publication(event),
            PublicationTarget::Connection(connection_id) => self
                .connections
                .decide_publication_for_conn(connection_id, event),
            PublicationTarget::Command(command_id) => self
                .connections
                .decide_publication_for_cmd(command_id, event),
        }
    }

    pub(super) fn gate_event(
        &mut self,
        event: BleEvent,
    ) -> Result<Option<BleEvent>, ReconciliationFault> {
        let Some(event) = self.initialization.gate_event(event)? else {
            return Ok(None);
        };
        let route = self.route_for_event(&event);
        match (event, route) {
            (event @ BleEvent::AdapterSnapshotChanged { .. }, _) => Ok(Some(event)),
            (event @ BleEvent::ConnectionStateChanged { .. }, _) => {
                self.connections.gate_event(event)
            }
            (
                event @ (BleEvent::ScanStarted { .. }
                | BleEvent::AdvertisementObserved { .. }
                | BleEvent::ScanStopped { .. }),
                _,
            ) => self.scan.gate_event(event),
            (event, Some(CommandRoute::Connection { connection_id })) => {
                self.connections.gate_event_for_conn(connection_id, event)
            }
            (event, Some(CommandRoute::TopLevel(kind))) => self.top_level.gate_event(kind, event),
            (event, Some(CommandRoute::ScanStart | CommandRoute::ScanStop)) => {
                self.scan.gate_event(event)
            }
            (event, Some(CommandRoute::Initialization)) => Ok(Some(event)),
            (event, None) => match self.connections.gate_event(event)? {
                Some(event) => self.scan.gate_event(event),
                None => Ok(None),
            },
        }
    }

    pub(super) fn record_event_evidence(
        &mut self,
        event: &BleEvent,
    ) -> Result<(), ReconciliationFault> {
        match event {
            BleEvent::AdapterSnapshotChanged { .. } => self.initialization.record_event(event),
            BleEvent::DevicesListed { .. } | BleEvent::PlatformPeerAdopted { .. } => {
                self.top_level.record_event(event);
            }
            BleEvent::ScanStarted { .. } | BleEvent::ScanStopped { .. } => {
                self.scan.record_event(event)
            }
            BleEvent::CommandCompleted { command_id, error } => {
                self.record_terminal(*command_id, error.clone());
            }
            _ => return self.connections.record_event(event),
        }
        Ok(())
    }

    pub(super) fn resolve_dispatch(
        &mut self,
        command_id: CommandId,
        result: &Result<(), CommandDispatchError>,
    ) -> DispatchResolution {
        let Some(route) = self.commands.route(command_id) else {
            return DispatchResolution::default();
        };
        match route {
            CommandRoute::Initialization => self
                .initialization
                .resolve_dispatch(command_id, result)
                .unwrap_or_default(),
            CommandRoute::TopLevel(kind) => {
                let resolution = self.top_level.resolve_dispatch(kind, command_id, result);
                if result.is_err() && resolution.is_some() {
                    self.remove_commands([command_id]);
                }
                resolution.unwrap_or_default()
            }
            CommandRoute::ScanStart | CommandRoute::ScanStop => {
                let resolution = self.scan.resolve_dispatch(command_id, result);
                if result.is_err() && resolution.is_some() {
                    self.remove_commands([command_id]);
                }
                resolution.unwrap_or_default()
            }
            CommandRoute::Connection { connection_id } => {
                let resolution =
                    self.connections
                        .resolve_dispatch_for_conn(connection_id, command_id, result);
                if result.is_err() && resolution.is_some() {
                    self.remove_commands([command_id]);
                }
                resolution.unwrap_or_default()
            }
        }
    }

    pub(super) fn record_terminal(&mut self, command_id: CommandId, error: Option<BleEventError>) {
        let is_err = error.is_some();
        let result = error.map_or(Ok(()), Err);
        if let Some(progress) = self.progress_mut(command_id) {
            progress.record_terminal(&result);
        }
        if is_err {
            self.connections.on_failed_connect_terminal(command_id);
        }
    }

    pub(super) fn is_connect_command(
        &self,
        connection_id: ConnectionId,
        command_id: CommandId,
    ) -> bool {
        self.connections
            .is_connect_command(connection_id, command_id)
    }

    pub(super) fn connect_command_for_conn(
        &self,
        connection_id: ConnectionId,
    ) -> Option<CommandId> {
        self.connections.connect_command_for_conn(connection_id)
    }

    pub(super) fn connection_for_command(&self, command_id: CommandId) -> Option<ConnectionId> {
        match self.commands.route(command_id) {
            Some(CommandRoute::Connection { connection_id }) => Some(connection_id),
            _ => None,
        }
    }

    pub(super) fn connection_for_failed_connect_terminal(
        &self,
        command_id: CommandId,
    ) -> Option<ConnectionId> {
        let connection_id = self.connection_for_command(command_id)?;
        self.connections
            .is_failed_connect_terminal(connection_id, command_id)
            .then_some(connection_id)
    }

    pub(super) fn is_connection_ended(&self, connection_id: ConnectionId) -> bool {
        self.connections.is_connection_ended(connection_id)
    }

    pub(super) fn is_connection_publication_deferred(&self, connection_id: ConnectionId) -> bool {
        self.connections
            .is_connection_publication_deferred(connection_id)
    }

    pub(super) fn waiter_result(&self, command_id: CommandId) -> Option<WaiterOutcome> {
        let route = self.commands.route(command_id)?;
        match route {
            CommandRoute::Initialization => self.initialization.waiter_result(command_id),
            CommandRoute::TopLevel(kind) => self.top_level.waiter_result(kind, command_id),
            CommandRoute::ScanStart | CommandRoute::ScanStop => self.scan.waiter_result(command_id),
            CommandRoute::Connection { connection_id } => self
                .connections
                .waiter_result_for_conn(connection_id, command_id),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct AdvanceRetirement {
    pub(super) retired_connections: Vec<(ConnectionId, Vec<CommandId>)>,
    pub(super) failed_disconnects: Vec<connections::FailedDisconnect>,
}

impl ReservationCoordinator {
    pub(super) fn advance_and_retire(&mut self) -> Result<AdvanceRetirement, WaiterError> {
        let initialization = self.initialization.advance_after_settlement();
        let mut retired = Vec::new();
        if let Ok(Some(command_id)) = &initialization {
            retired.push(*command_id);
        }
        retired.extend(self.top_level.retire_completed());
        let connection_retirement = self.connections.retire_completed_with_failed_disconnects();
        retired.extend(connection_retirement.retired_commands);
        retired.extend(self.scan.retire_completed());
        self.remove_commands(retired);
        initialization.map(|_| AdvanceRetirement {
            retired_connections: connection_retirement.retired_connections,
            failed_disconnects: connection_retirement.failed_disconnects,
        })
    }
}

pub(super) fn is_connection_lost(event: &BleEvent, expected: ConnectionId) -> bool {
    matches!(
        event,
        BleEvent::ConnectionStateChanged {
            connection_id,
            result: ConnectionStateResult::Ok { state: ConnectionState::Disconnected },
            ..
        } if *connection_id == expected
    ) || matches!(
        event,
        BleEvent::ConnectionStateChanged {
            command_id: None,
            connection_id,
            result: ConnectionStateResult::Err { .. },
        } if *connection_id == expected
    )
}

/// Delayed terminal loss correlated with the immediately preceding failed disconnect command.
/// Both `Ok(Disconnected)` and `Err { .. }` are valid late disconnect outcomes from that attempt.
pub(super) fn is_failed_disconnect_loss(
    event: &BleEvent,
    expected: ConnectionId,
    last_failed_disconnect: Option<CommandId>,
) -> bool {
    matches!(
        event,
        BleEvent::ConnectionStateChanged {
            command_id: Some(id),
            connection_id,
            result: ConnectionStateResult::Err { .. }
                | ConnectionStateResult::Ok {
                    state: ConnectionState::Disconnected,
                },
        } if *connection_id == expected && last_failed_disconnect == Some(*id)
    )
}

pub(super) fn is_connect_terminal(event: &BleEvent, connect_cmd: CommandId) -> bool {
    matches!(
        event,
        BleEvent::CommandCompleted { command_id, .. } if *command_id == connect_cmd
    )
}

pub(super) fn is_connect_terminal_failure(event: &BleEvent, connect_cmd: CommandId) -> bool {
    matches!(
        event,
        BleEvent::CommandCompleted {
            command_id,
            error: Some(_),
        } if *command_id == connect_cmd
    )
}

pub(super) fn is_connect_loss(
    event: &BleEvent,
    expected: ConnectionId,
    connect_cmd: CommandId,
) -> bool {
    matches!(
        event,
        BleEvent::ConnectionStateChanged {
            command_id: Some(id),
            connection_id,
            result: ConnectionStateResult::Err { .. },
        } if *connection_id == expected && *id == connect_cmd
    ) || is_connect_terminal_failure(event, connect_cmd)
}

pub(super) fn has_earlier_subscription_terminal(
    events: &[BleEvent],
    connection: ConnectionId,
    session: GattSessionId,
    subscription: SubscriptionId,
) -> bool {
    events.iter().any(|event| {
        is_connection_lost(event, connection)
            || matches!(
                event,
                BleEvent::ConnectionStateChanged {
                    connection_id,
                    result: ConnectionStateResult::Err { .. },
                    ..
                } if *connection_id == connection
            )
            || matches!(
                event,
                BleEvent::GattInvalidated {
                    connection_id,
                    gatt_session_id,
                    ..
                } if *connection_id == connection && *gatt_session_id == session
            )
            || matches!(
                event,
                BleEvent::NotificationStateChanged {
                    connection_id,
                    gatt_session_id,
                    subscription_id: sub_id,
                    state: bleng_core::NotificationState::Disabled,
                    ..
                } if *connection_id == connection
                    && *gatt_session_id == session
                    && *sub_id == subscription
            )
    })
}
