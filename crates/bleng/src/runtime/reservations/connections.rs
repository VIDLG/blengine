use std::collections::HashMap;

use bleng_core::{
    BleEvent, CommandDispatchError, CommandId, ConnectionId, ConnectionState,
    ConnectionStateResult, GattCharacteristicId, GattDescriptorId, GattSessionId,
    NotificationModeRequest, PeripheralId, SubscriptionId,
};

use crate::waiter::{WaiterError, WaiterOutcome};

use super::{
    CancellationDecision, CommandProgress, DispatchResolution, GattAccess, IoKind,
    PublicationDecision, ReconciliationFault, connection::ConnectionReservation,
};

/// Actor-local ownership of connection lifecycles, keyed only by peripheral.
/// Command routes select non-state callbacks; state callbacks first select the
/// affected connection. Terminals without a route can use the retained command
/// inventory. Only this container inserts and removes connection roots.
#[derive(Default)]
pub(in crate::runtime) struct ConnectionReservations {
    by_peripheral: HashMap<PeripheralId, ConnectionReservation>,
}

impl super::ReservationCoordinator {
    /// Dispatch gates intentionally capture broad evidence. Only the reserved pair
    /// can bind a connection lane, including when that evidence is replayed.
    pub(in crate::runtime) fn is_foreign_connected(&self, event: &BleEvent) -> bool {
        let BleEvent::ConnectionStateChanged {
            command_id,
            connection_id,
            result:
                ConnectionStateResult::Ok {
                    state: ConnectionState::Connected,
                },
        } = event
        else {
            return false;
        };
        !self
            .connections
            .reserved_for_conn(*connection_id)
            .is_some_and(|link| command_id.is_some_and(|id| link.owns_root_command(id)))
    }
}

impl ConnectionReservations {
    // Admission.

    pub(in crate::runtime) fn require_peripheral_available(
        &self,
        peripheral_id: PeripheralId,
    ) -> Result<(), WaiterError> {
        if self.by_peripheral.contains_key(&peripheral_id) {
            return Err(WaiterError::PeripheralBusy);
        }
        Ok(())
    }

    pub(in crate::runtime) fn validate_disconnect(
        &self,
        connection_id: ConnectionId,
    ) -> Result<PeripheralId, WaiterError> {
        let (peripheral_id, connection) = self.require_entry_for_conn(connection_id)?;
        connection.validate_disconnect()?;
        Ok(peripheral_id)
    }

    pub(in crate::runtime) fn validate_gatt_discovery(
        &self,
        connection_id: ConnectionId,
    ) -> Result<PeripheralId, WaiterError> {
        let (peripheral_id, connection) = self.require_entry_for_conn(connection_id)?;
        connection.validate_gatt_discovery()?;
        Ok(peripheral_id)
    }

    pub(in crate::runtime) fn validate_connection_io(
        &self,
        connection_id: ConnectionId,
    ) -> Result<PeripheralId, WaiterError> {
        let (peripheral_id, connection) = self.require_entry_for_conn(connection_id)?;
        connection.validate_connection_io()?;
        Ok(peripheral_id)
    }

    pub(in crate::runtime) fn validate_descriptor_access(
        &self,
        connection_id: ConnectionId,
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
        descriptor_id: GattDescriptorId,
    ) -> Result<PeripheralId, WaiterError> {
        let (peripheral_id, connection) = self.require_entry_for_conn(connection_id)?;
        connection.validate_descriptor_access(session_id, characteristic_id, descriptor_id)?;
        Ok(peripheral_id)
    }

    pub(in crate::runtime) fn validate_gatt_access(
        &self,
        connection_id: ConnectionId,
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
        access: GattAccess,
    ) -> Result<PeripheralId, WaiterError> {
        let (peripheral_id, connection) = self.require_entry_for_conn(connection_id)?;
        connection.validate_gatt_access(session_id, characteristic_id, access)?;
        Ok(peripheral_id)
    }

    pub(in crate::runtime) fn validate_notification_enable(
        &self,
        connection_id: ConnectionId,
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
    ) -> Result<PeripheralId, WaiterError> {
        self.validate_gatt_access(
            connection_id,
            session_id,
            characteristic_id,
            GattAccess::EnableNotifications,
        )
    }

    pub(in crate::runtime) fn validate_notification_disable(
        &self,
        connection_id: ConnectionId,
        session_id: GattSessionId,
        subscription_id: SubscriptionId,
    ) -> Result<(PeripheralId, GattCharacteristicId), WaiterError> {
        let (peripheral_id, connection) = self.require_entry_for_conn(connection_id)?;
        let characteristic =
            connection.validate_notification_disable(session_id, subscription_id)?;
        Ok((peripheral_id, characteristic))
    }

    // Installation after admission and submission claim.

    pub(in crate::runtime) fn reserve_connection(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
        connection_id: ConnectionId,
    ) {
        let std::collections::hash_map::Entry::Vacant(entry) =
            self.by_peripheral.entry(peripheral_id)
        else {
            panic!("validated peripheral already has a connection reservation");
        };
        entry.insert(ConnectionReservation::new(command_id, connection_id));
    }

    delegate::delegate! {
        to |peripheral_id: PeripheralId| self.reserved_for_peripheral_mut(peripheral_id) {
            /// Registers a disconnect transition on an existing connection.
            pub(in crate::runtime) fn reserve_disconnect(&mut self, command_id: CommandId) -> CommandId;

            /// Registers a GATT discovery transition while preserving any committed database.
            pub(in crate::runtime) fn reserve_gatt_discovery(
                &mut self,
                command_id: CommandId,
                session_id: GattSessionId,
                validity: Option<tokio_util::sync::DropGuard>,
            );

            /// Registers a connection-local one-shot link or GATT I/O operation.
            pub(in crate::runtime) fn reserve_io(&mut self, command_id: CommandId, kind: IoKind);

            pub(in crate::runtime) fn reserve_notification_enable(
                &mut self,
                command_id: CommandId,
                subscription_id: SubscriptionId,
                session_id: GattSessionId,
                characteristic_id: GattCharacteristicId,
                mode: NotificationModeRequest,
            );

            /// Registers a notification disable transition on an active subscription.
            pub(in crate::runtime) fn reserve_notification_disable(
                &mut self,
                command_id: CommandId,
                subscription_id: SubscriptionId,
            );
        }
    }

    // Command queries.

    pub(in crate::runtime) fn progress_for_conn(
        &self,
        connection_id: ConnectionId,
        command_id: CommandId,
    ) -> Option<&CommandProgress> {
        self.reserved_for_conn(connection_id)?
            .progress_for_cmd(command_id)
    }

    pub(in crate::runtime) fn progress_for_conn_mut(
        &mut self,
        connection_id: ConnectionId,
        command_id: CommandId,
    ) -> Option<&mut CommandProgress> {
        self.reserved_for_conn_mut(connection_id)?
            .progress_for_cmd_mut(command_id)
    }

    delegate::delegate! {
        to |connection_id: ConnectionId| self.reserved_for_conn(connection_id)? {
            pub(super) fn disconnect_command(&self) -> Option<CommandId>;
        }
    }

    pub(super) fn matches_disconnect_command(
        &self,
        connection_id: ConnectionId,
        command_id: CommandId,
    ) -> bool {
        self.reserved_for_conn(connection_id)
            .is_some_and(|connection| connection.matches_disconnect_command(command_id))
    }

    pub(super) fn survives_disconnect(
        &self,
        connection_id: ConnectionId,
        command_id: CommandId,
    ) -> bool {
        self.reserved_for_conn(connection_id)
            .is_some_and(|connection| connection.survives_disconnect(command_id))
    }

    /// Collects accepted commands for loss settlement without exposing connection records.
    pub(super) fn accepted_command_ids(&self, connection_id: ConnectionId) -> Vec<CommandId> {
        self.reserved_for_conn(connection_id)
            .map(ConnectionReservation::accepted_command_ids)
            .unwrap_or_default()
    }

    // Dispatch and evidence.

    pub(in crate::runtime) fn is_foreign_disconnect(&self, event: &BleEvent) -> bool {
        // Both variants end observation lanes. Only the link lifecycle commands
        // can report a correlated end; an uncorrelated loss remains passive.
        let BleEvent::ConnectionStateChanged {
            command_id: Some(command_id),
            connection_id,
            result:
                ConnectionStateResult::Err { .. }
                | ConnectionStateResult::Ok {
                    state: ConnectionState::Disconnected,
                },
        } = event
        else {
            return false;
        };
        match self.reserved_for_conn(*connection_id) {
            Some(connection) => connection.is_foreign_disconnect(*command_id),
            // Mirror `is_foreign_connected`: any command-correlated disconnect/error on an
            // unreserved `connection_id` (including pre-admission) is foreign.
            None => true,
        }
    }

    /// Gates live callbacks before publication; this is not an ownership query.
    /// Some(event) passes through, including owned events needing no buffering.
    /// None retains the event pending dispatch resolution; overflow is an error.
    pub(in crate::runtime) fn gate_event(
        &mut self,
        event: BleEvent,
    ) -> Result<Option<BleEvent>, ReconciliationFault> {
        let connection = match &event {
            BleEvent::CommandCompleted { command_id, .. } => self.reserved_for_cmd_mut(*command_id),
            _ => Self::connection_id_for_event(&event)
                .and_then(|connection_id| self.reserved_for_conn_mut(connection_id)),
        };
        if let Some(connection) = connection
            && connection.try_buffer_dispatch_pending_event(&event)?
        {
            return Ok(None);
        }

        // A state callback may name a different connect by command ID. All gates
        // on the affected connection must precede this broad connect fallback.
        if let BleEvent::ConnectionStateChanged {
            command_id: Some(command_id),
            connection_id,
            ..
        } = &event
            && let Some(connection) = self.by_peripheral.values_mut().find(|connection| {
                !connection.matches_connection_id(*connection_id)
                    && connection.owns_root_command(*command_id)
            })
            && connection.try_buffer_dispatch_pending_event(&event)?
        {
            return Ok(None);
        }
        Ok(Some(event))
    }

    pub(super) fn gate_event_for_conn(
        &mut self,
        connection_id: ConnectionId,
        event: BleEvent,
    ) -> Result<Option<BleEvent>, ReconciliationFault> {
        let Some(connection) = self.reserved_for_conn_mut(connection_id) else {
            return Ok(Some(event));
        };
        if connection.try_buffer_dispatch_pending_event(&event)? {
            return Ok(None);
        }
        Ok(Some(event))
    }

    pub(in crate::runtime) fn record_event(
        &mut self,
        event: &BleEvent,
    ) -> Result<(), ReconciliationFault> {
        // Notification values belong to publication, not command-completion evidence.
        if matches!(event, BleEvent::NotificationReceived { .. }) {
            return Ok(());
        }
        let Some(connection_id) = Self::connection_id_for_event(event) else {
            return Ok(());
        };
        if let Some(connection) = self.reserved_for_conn_mut(connection_id) {
            connection.record_event(event)?;
        }
        Ok(())
    }

    /// Resolves a command through its actor-provided connection route.
    /// The route selects the connection; the connection still owns
    /// the operation-specific evidence and command progress.
    pub(in crate::runtime) fn resolve_dispatch_for_conn(
        &mut self,
        connection_id: ConnectionId,
        command_id: CommandId,
        result: &Result<(), CommandDispatchError>,
    ) -> Option<DispatchResolution> {
        let (peripheral_id, connection) = self.reserved_entry_for_conn_mut(connection_id)?;
        let root_rejected = result.is_err() && connection.owns_root_command(command_id);
        let resolution = connection.resolve_dispatch(command_id, result)?;
        if root_rejected {
            self.by_peripheral.remove(&peripheral_id);
        }
        Some(resolution)
    }

    // Cancellation.

    delegate::delegate! {
        to |connection_id: ConnectionId| self.reserved_for_conn_mut(connection_id)? {
            #[call(request_cancellation)]
            pub(super) fn request_cancellation_for_conn(
                &mut self,
                command_id: CommandId,
            ) -> Option<CancellationDecision>;
        }
    }

    // Public event ordering.

    pub(super) fn decide_publication_for_conn(
        &mut self,
        connection_id: ConnectionId,
        event: &BleEvent,
    ) -> Result<PublicationDecision, ReconciliationFault> {
        match self.reserved_for_conn_mut(connection_id) {
            Some(connection) => connection.decide_publication(event),
            None => Ok(PublicationDecision::Publish),
        }
    }

    pub(super) fn decide_publication_for_cmd(
        &mut self,
        command_id: CommandId,
        event: &BleEvent,
    ) -> Result<PublicationDecision, ReconciliationFault> {
        match self.reserved_for_cmd_mut(command_id) {
            Some(connection) => connection.decide_publication(event),
            None => Ok(PublicationDecision::Publish),
        }
    }

    pub(super) fn defer_start_action_if_deferred_for_conn(
        &mut self,
        connection_id: ConnectionId,
        action: super::publication::DeferredStartAction,
    ) -> Result<(), super::publication::DeferredStartAction> {
        match self.reserved_for_conn_mut(connection_id) {
            Some(connection) => connection.defer_start_action_if_deferred(action),
            None => Err(action),
        }
    }

    pub(super) fn take_cancellation_public_events_for_conn(
        &mut self,
        connection_id: ConnectionId,
        command_id: CommandId,
    ) -> (Vec<BleEvent>, Vec<super::publication::DeferredStartAction>) {
        self.reserved_for_conn_mut(connection_id)
            .map(|connection| connection.take_cancellation_public_events(command_id))
            .unwrap_or_default()
    }

    // Caller results and reservation retirement.

    delegate::delegate! {
        to |connection_id: ConnectionId| self.reserved_for_conn(connection_id)? {
            #[call(waiter_result)]
            pub(in crate::runtime) fn waiter_result_for_conn(
                &self,
                command_id: CommandId,
            ) -> Option<WaiterOutcome>;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::runtime) struct FailedDisconnect {
    pub(in crate::runtime) connection_id: ConnectionId,
    pub(in crate::runtime) connect_command_id: CommandId,
    pub(in crate::runtime) disconnect_command_id: CommandId,
}

pub(in crate::runtime) struct ConnectionRetirement {
    pub(in crate::runtime) retired_commands: Vec<CommandId>,
    pub(in crate::runtime) retired_connections: Vec<(ConnectionId, Vec<CommandId>)>,
    pub(in crate::runtime) failed_disconnects: Vec<FailedDisconnect>,
}

impl ConnectionReservations {
    pub(super) fn connect_command_for_conn(
        &self,
        connection_id: ConnectionId,
    ) -> Option<CommandId> {
        self.reserved_for_conn(connection_id)
            .map(ConnectionReservation::connect_command_id)
    }

    pub(super) fn on_failed_connect_terminal(&mut self, command_id: CommandId) {
        if let Some(connection) = self.reserved_for_cmd_mut(command_id)
            && connection.has_failed_connect_terminal(command_id)
        {
            connection.record_failed_connect_terminal();
        }
    }

    pub(super) fn is_connect_command(
        &self,
        connection_id: ConnectionId,
        command_id: CommandId,
    ) -> bool {
        self.reserved_for_conn(connection_id)
            .is_some_and(|connection| connection.owns_root_command(command_id))
    }

    pub(super) fn is_failed_connect_terminal(
        &self,
        connection_id: ConnectionId,
        command_id: CommandId,
    ) -> bool {
        self.reserved_for_conn(connection_id)
            .is_some_and(|connection| connection.has_failed_connect_terminal(command_id))
    }

    pub(super) fn is_connection_ended(&self, connection_id: ConnectionId) -> bool {
        self.reserved_for_conn(connection_id)
            .is_some_and(ConnectionReservation::is_ended)
    }

    pub(super) fn is_connection_publication_deferred(&self, connection_id: ConnectionId) -> bool {
        self.reserved_for_conn(connection_id)
            .is_some_and(ConnectionReservation::is_publication_deferred)
    }

    /// Call only after settling affected waiters, including after late callbacks.
    /// Releases completed child operations and connection roots, returning every
    /// command route that can now be removed from the coordinator alongside any
    /// whole retired connections whose still-pending child waiters/lanes must end.
    pub(in crate::runtime) fn retire_completed_with_failed_disconnects(
        &mut self,
    ) -> ConnectionRetirement {
        let mut retired_commands = Vec::new();
        let mut retired_connections = Vec::new();
        let mut failed_disconnects = Vec::new();
        self.by_peripheral.retain(|_, connection| {
            let (ops, failed_disconnect) = connection.retire_completed_operations();
            retired_commands.extend(ops);
            if connection.is_retirable() {
                connection.confirm_retired();
                let connection_commands: Vec<CommandId> = connection.command_ids().collect();
                retired_commands.extend(connection_commands.iter().copied());
                retired_connections.push((connection.connection_id(), connection_commands));
                false
            } else {
                if let Some(command_id) = failed_disconnect {
                    failed_disconnects.push(FailedDisconnect {
                        connection_id: connection.connection_id(),
                        connect_command_id: connection.connect_command_id(),
                        disconnect_command_id: command_id,
                    });
                }
                true
            }
        });
        ConnectionRetirement {
            retired_commands,
            retired_connections,
            failed_disconnects,
        }
    }
}

impl ConnectionReservations {
    // Private lookup; entry variants also retain the peripheral key.

    /// Admission must have validated this peripheral before installing a child command.
    fn reserved_for_peripheral_mut(
        &mut self,
        peripheral_id: PeripheralId,
    ) -> &mut ConnectionReservation {
        self.by_peripheral
            .get_mut(&peripheral_id)
            .expect("validated connection")
    }

    /// See [`ConnectionReservation::is_awaiting_any_dispatch_result`]; an unknown connection has
    /// nothing in flight and is never a reason to wait.
    pub(in crate::runtime) fn is_awaiting_dispatch_result(
        &self,
        connection_id: ConnectionId,
    ) -> bool {
        self.reserved_for_conn(connection_id)
            .is_some_and(ConnectionReservation::is_awaiting_any_dispatch_result)
    }

    fn reserved_for_conn(&self, connection_id: ConnectionId) -> Option<&ConnectionReservation> {
        self.reserved_entry_for_conn(connection_id)
            .map(|(_, connection)| connection)
    }

    fn reserved_for_conn_mut(
        &mut self,
        connection_id: ConnectionId,
    ) -> Option<&mut ConnectionReservation> {
        self.reserved_entry_for_conn_mut(connection_id)
            .map(|(_, connection)| connection)
    }

    // Entry lookups retain the peripheral key for validation results or root removal.
    fn reserved_entry_for_conn(
        &self,
        connection_id: ConnectionId,
    ) -> Option<(PeripheralId, &ConnectionReservation)> {
        self.by_peripheral
            .iter()
            .find(|(_, connection)| connection.matches_connection_id(connection_id))
            .map(|(peripheral_id, connection)| (*peripheral_id, connection))
    }

    fn reserved_entry_for_conn_mut(
        &mut self,
        connection_id: ConnectionId,
    ) -> Option<(PeripheralId, &mut ConnectionReservation)> {
        self.by_peripheral
            .iter_mut()
            .find(|(_, connection)| connection.matches_connection_id(connection_id))
            .map(|(peripheral_id, connection)| (*peripheral_id, connection))
    }

    /// Only checks existence; operation-specific admission remains on the reservation.
    fn require_entry_for_conn(
        &self,
        connection_id: ConnectionId,
    ) -> Result<(PeripheralId, &ConnectionReservation), WaiterError> {
        self.reserved_entry_for_conn(connection_id)
            .ok_or(WaiterError::ConnectionNotActive)
    }

    fn reserved_for_cmd_mut(
        &mut self,
        command_id: CommandId,
    ) -> Option<&mut ConnectionReservation> {
        self.by_peripheral
            .values_mut()
            .find(|connection| connection.owns_command(command_id))
    }

    pub(super) fn connection_id_for_event(event: &BleEvent) -> Option<ConnectionId> {
        match event {
            BleEvent::ConnectionStateChanged { connection_id, .. }
            | BleEvent::RssiRead { connection_id, .. }
            | BleEvent::MtuRead { connection_id, .. }
            | BleEvent::PhyRead { connection_id, .. }
            | BleEvent::BondStateChanged { connection_id, .. }
            | BleEvent::CharacteristicRead { connection_id, .. }
            | BleEvent::CharacteristicWritten { connection_id, .. }
            | BleEvent::DescriptorRead { connection_id, .. }
            | BleEvent::DescriptorWritten { connection_id, .. }
            | BleEvent::NotificationStateChanged { connection_id, .. }
            | BleEvent::NotificationReceived { connection_id, .. }
            | BleEvent::GattInvalidated { connection_id, .. } => Some(*connection_id),
            BleEvent::GattDiscovered { database, .. } => Some(database.connection_id),
            BleEvent::AdapterSnapshotChanged { .. }
            | BleEvent::ScanStarted { .. }
            | BleEvent::AdvertisementObserved { .. }
            | BleEvent::ScanStopped { .. }
            | BleEvent::DevicesListed { .. }
            | BleEvent::PlatformPeerAdopted { .. }
            | BleEvent::CompanionPresenceChanged { .. }
            | BleEvent::CommandCompleted { .. }
            | BleEvent::BackendError { .. } => None,
        }
    }
}
