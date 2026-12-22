use bleng_core::{
    BleCommand, BondState, ConnectCommand, ConnectionId, ConnectionPriority, CreateBondCommand,
    DisconnectCommand, DiscoverGattCommand, GattDatabase, GattSessionId, MtuCommand, MtuInfo,
    PeripheralId, PhyCommand, PhyInfo, PhyPreference, ReadRssiCommand, RefreshGattCacheCommand,
    RemoveBondCommand, SetConnectionPriorityCommand,
};

use super::{BlengActor, CommandRoute, OperationSpec};
use crate::{
    runtime::{reservations::IoKind, shared::OperationSubmission},
    waiter::WaiterSuccess,
};

pub(crate) struct BeginConnect {
    pub(crate) submission: OperationSubmission<ConnectionId>,
    pub(crate) peripheral_id: PeripheralId,
    pub(crate) auto_connect: bool,
}

pub(crate) struct BeginDisconnect {
    pub(crate) submission: OperationSubmission,
    pub(crate) connection: ConnectionId,
}

pub(crate) struct BeginDiscoverGatt {
    pub(crate) submission: OperationSubmission<GattSessionId>,
    pub(crate) validity: Option<tokio_util::sync::DropGuard>,
    pub(crate) connection: ConnectionId,
}

pub(crate) struct BeginRssi {
    pub(crate) submission: OperationSubmission,
    pub(crate) connection: ConnectionId,
}

pub(crate) struct BeginMtu {
    pub(crate) submission: OperationSubmission,
    pub(crate) connection: ConnectionId,
    pub(crate) request: Option<u16>,
}

pub(crate) struct BeginPhy {
    pub(crate) submission: OperationSubmission,
    pub(crate) connection: ConnectionId,
    pub(crate) request: Option<PhyPreference>,
}

pub(crate) struct BeginSetConnectionPriority {
    pub(crate) submission: OperationSubmission,
    pub(crate) connection: ConnectionId,
    pub(crate) priority: ConnectionPriority,
}

pub(crate) enum BondAction {
    Create { pin: Option<String> },
    Remove,
}

impl BondAction {
    pub(crate) fn success_state(&self) -> BondState {
        match self {
            Self::Create { .. } => BondState::Bonded,
            Self::Remove => BondState::None,
        }
    }
}

pub(crate) struct BeginBond {
    pub(crate) submission: OperationSubmission,
    pub(crate) connection: ConnectionId,
    pub(crate) action: BondAction,
}

pub(crate) struct BeginRefreshGattCache {
    pub(crate) submission: OperationSubmission,
    pub(crate) connection: ConnectionId,
}

impl OperationSpec for BeginConnect {
    type Resource = ConnectionId;
    type Output = ConnectionId;
    type Correlation = ();

    fn admission_scope(&self) -> Option<ConnectionId> {
        None
    }

    fn correlation(&self) -> Self::Correlation {}

    fn decode_success(
        (): Self::Correlation,
        resource: Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::Connected(found) if found == resource => Some(found),
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_operation(self.submission.clone(), |actor| {
            actor.require_initialized()?;
            actor.require_peripheral_available(self.peripheral_id)?;
            let connection_id: ConnectionId = actor.allocate_resource_id()?.into();
            let command_id = actor.register_operation_waiter(
                &self.submission,
                CommandRoute::Connection { connection_id },
            )?;
            actor.dispatch_command(
                &self.submission,
                command_id,
                |reservations| {
                    reservations.reserve_connection(self.peripheral_id, command_id, connection_id);
                },
                ConnectCommand {
                    command_id,
                    connection_id,
                    peripheral_id: self.peripheral_id,
                    auto_connect: self.auto_connect,
                },
            )?;
            Ok(connection_id)
        });
    }
}

impl OperationSpec for BeginDisconnect {
    type Resource = ();
    type Output = ();
    type Correlation = ConnectionId;

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.connection)
    }

    fn is_cancellable() -> bool {
        false
    }

    fn correlation(&self) -> Self::Correlation {
        self.connection
    }

    fn decode_success(
        connection: Self::Correlation,
        (): Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::Disconnected(found) if found == connection => Some(()),
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        let connection = self.connection;
        actor.admit_operation(self.submission.clone(), |actor| {
            actor.require_initialized()?;
            let peripheral_id = actor.validate_disconnect(connection)?;
            let command_id = actor.register_disconnect_waiter(&self.submission, connection)?;
            let observations = std::sync::Arc::clone(&actor.observations);
            actor.dispatch_command(
                &self.submission,
                command_id,
                move |reservations| {
                    let connect = reservations.reserve_disconnect(peripheral_id, command_id);
                    observations.expect_operator_disconnect(connect, connection);
                },
                DisconnectCommand {
                    command_id,
                    connection_id: connection,
                },
            )
        });
    }
}

impl OperationSpec for BeginDiscoverGatt {
    type Resource = GattSessionId;
    type Output = GattDatabase;
    type Correlation = ConnectionId;

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.connection)
    }

    fn correlation(&self) -> Self::Correlation {
        self.connection
    }

    fn decode_success(
        connection: Self::Correlation,
        resource: Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::GattDiscovered(database)
                if database.connection_id == connection && database.gatt_session_id == resource =>
            {
                Some(database)
            }
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_operation(self.submission.clone(), |actor| {
            actor.require_initialized()?;
            let peripheral_id = actor.validate_gatt_discovery(self.connection)?;
            let session_id: GattSessionId = actor.allocate_resource_id()?.into();
            let command_id = actor.register_operation_waiter(
                &self.submission,
                CommandRoute::Connection {
                    connection_id: self.connection,
                },
            )?;
            actor.dispatch_command(
                &self.submission,
                command_id,
                |reservations| {
                    reservations.reserve_gatt_discovery(
                        peripheral_id,
                        command_id,
                        session_id,
                        self.validity,
                    );
                },
                DiscoverGattCommand {
                    command_id,
                    connection_id: self.connection,
                    gatt_session_id: session_id,
                },
            )?;
            Ok(session_id)
        });
    }
}

impl OperationSpec for BeginRssi {
    type Resource = ();
    type Output = i16;
    type Correlation = ConnectionId;

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.connection)
    }

    fn correlation(&self) -> Self::Correlation {
        self.connection
    }

    fn decode_success(
        connection: Self::Correlation,
        (): Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::RssiRead(found_connection, value) if found_connection == connection => {
                Some(value)
            }
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_connection_io(
            self.submission,
            self.connection,
            IoKind::Rssi,
            |command_id| ReadRssiCommand {
                command_id,
                connection_id: self.connection,
            },
        );
    }
}

impl OperationSpec for BeginMtu {
    type Resource = ();
    type Output = MtuInfo;
    type Correlation = ConnectionId;

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.connection)
    }

    fn correlation(&self) -> Self::Correlation {
        self.connection
    }

    fn decode_success(
        connection: Self::Correlation,
        (): Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::MtuRead(found_connection, info) if found_connection == connection => {
                Some(info)
            }
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_connection_io(
            self.submission,
            self.connection,
            if self.request.is_none() {
                IoKind::MtuSnapshot
            } else {
                IoKind::Mtu
            },
            |command_id| MtuCommand {
                command_id,
                connection_id: self.connection,
                request: self.request,
            },
        );
    }
}

impl OperationSpec for BeginPhy {
    type Resource = ();
    type Output = PhyInfo;
    type Correlation = ConnectionId;

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.connection)
    }

    fn correlation(&self) -> Self::Correlation {
        self.connection
    }

    fn decode_success(
        connection: Self::Correlation,
        (): Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::PhyRead(found_connection, info) if found_connection == connection => {
                Some(info)
            }
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_connection_io(
            self.submission,
            self.connection,
            IoKind::Phy,
            |command_id| PhyCommand {
                command_id,
                connection_id: self.connection,
                request: self.request,
            },
        );
    }
}

impl OperationSpec for BeginSetConnectionPriority {
    type Resource = ();
    type Output = ();
    type Correlation = ConnectionId;

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.connection)
    }

    fn correlation(&self) -> Self::Correlation {
        self.connection
    }

    fn decode_success(
        connection: Self::Correlation,
        (): Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::ConnectionPriorityAccepted(found_connection)
                if found_connection == connection =>
            {
                Some(())
            }
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_connection_io(
            self.submission,
            self.connection,
            IoKind::Priority,
            |command_id| SetConnectionPriorityCommand {
                command_id,
                connection_id: self.connection,
                priority: self.priority,
            },
        );
    }
}

impl OperationSpec for BeginBond {
    type Resource = ();
    type Output = BondState;
    type Correlation = ConnectionId;

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.connection)
    }

    fn correlation(&self) -> Self::Correlation {
        self.connection
    }

    fn decode_success(
        connection: Self::Correlation,
        (): Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::BondState(found_connection, state) if found_connection == connection => {
                Some(state)
            }
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        let connection_id = self.connection;
        let kind = IoKind::Bond(self.action.success_state());
        actor.admit_connection_io(
            self.submission,
            connection_id,
            kind,
            move |command_id| match self.action {
                BondAction::Create { pin } => BleCommand::from(CreateBondCommand {
                    command_id,
                    connection_id,
                    pin,
                }),
                BondAction::Remove => BleCommand::from(RemoveBondCommand {
                    command_id,
                    connection_id,
                }),
            },
        );
    }
}

impl OperationSpec for BeginRefreshGattCache {
    type Resource = ();
    type Output = ();
    type Correlation = ConnectionId;

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.connection)
    }

    fn correlation(&self) -> Self::Correlation {
        self.connection
    }

    fn decode_success(
        connection: Self::Correlation,
        (): Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::GattCacheRefreshed(found_connection)
                if found_connection == connection =>
            {
                Some(())
            }
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_validated_io(
            self.submission,
            self.connection,
            |actor| {
                actor.validate_gatt_discovery(self.connection)?;
                // Refresh shares the discovery barrier and also allocates an I/O slot.
                actor.validate_connection_io(self.connection)
            },
            IoKind::Refresh,
            |command_id| RefreshGattCacheCommand {
                command_id,
                connection_id: self.connection,
            },
        );
    }
}
