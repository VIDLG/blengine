use bleng_core::{
    ConnectionId, GattCharacteristicId, GattDescriptorId, GattSessionId, ReadCharacteristicCommand,
    ReadDescriptorCommand, WriteCharacteristicCommand, WriteDescriptorCommand, WriteType,
};

use super::{BlengActor, OperationSpec};
use crate::{
    runtime::{
        reservations::{GattAccess, IoKind},
        shared::OperationSubmission,
    },
    waiter::WaiterSuccess,
};

pub(crate) struct BeginRead {
    pub(crate) submission: OperationSubmission,
    pub(crate) connection: ConnectionId,
    pub(crate) session: GattSessionId,
    pub(crate) characteristic: GattCharacteristicId,
}

pub(crate) struct BeginWrite {
    pub(crate) submission: OperationSubmission,
    pub(crate) connection: ConnectionId,
    pub(crate) session: GattSessionId,
    pub(crate) characteristic: GattCharacteristicId,
    pub(crate) value: Vec<u8>,
    pub(crate) write_type: WriteType,
}

pub(crate) struct BeginReadDescriptor {
    pub(crate) submission: OperationSubmission,
    pub(crate) connection: ConnectionId,
    pub(crate) session: GattSessionId,
    pub(crate) characteristic: GattCharacteristicId,
    pub(crate) descriptor: GattDescriptorId,
}

pub(crate) struct BeginWriteDescriptor {
    pub(crate) submission: OperationSubmission,
    pub(crate) connection: ConnectionId,
    pub(crate) session: GattSessionId,
    pub(crate) characteristic: GattCharacteristicId,
    pub(crate) descriptor: GattDescriptorId,
    pub(crate) value: Vec<u8>,
}

impl OperationSpec for BeginRead {
    type Resource = ();
    type Output = Vec<u8>;
    type Correlation = (ConnectionId, GattSessionId, GattCharacteristicId);

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.connection)
    }

    fn correlation(&self) -> Self::Correlation {
        (self.connection, self.session, self.characteristic)
    }

    fn decode_success(
        (connection, session, characteristic): Self::Correlation,
        (): Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::CharacteristicRead {
                connection_id,
                gatt_session_id,
                characteristic_id,
                value,
            } if connection_id == connection
                && gatt_session_id == session
                && characteristic_id == characteristic =>
            {
                Some(value)
            }
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_validated_io(
            self.submission,
            self.connection,
            |actor| {
                actor.validate_gatt_access(
                    self.connection,
                    self.session,
                    self.characteristic,
                    GattAccess::Read(actor.value_callback_mode()?),
                )
            },
            IoKind::Read {
                session_id: self.session,
                characteristic_id: self.characteristic,
            },
            |command_id| ReadCharacteristicCommand {
                command_id,
                connection_id: self.connection,
                gatt_session_id: self.session,
                characteristic_id: self.characteristic,
            },
        );
    }
}

impl OperationSpec for BeginWrite {
    type Resource = ();
    type Output = ();
    type Correlation = (ConnectionId, GattSessionId, GattCharacteristicId);

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.connection)
    }

    fn correlation(&self) -> Self::Correlation {
        (self.connection, self.session, self.characteristic)
    }

    fn decode_success(
        (connection, session, characteristic): Self::Correlation,
        (): Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::CharacteristicWritten(
                found_connection,
                found_session,
                found_characteristic,
            ) if found_connection == connection
                && found_session == session
                && found_characteristic == characteristic =>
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
                actor.validate_gatt_access(
                    self.connection,
                    self.session,
                    self.characteristic,
                    GattAccess::Write,
                )
            },
            IoKind::Write {
                session_id: self.session,
                characteristic_id: self.characteristic,
            },
            |command_id| WriteCharacteristicCommand {
                command_id,
                connection_id: self.connection,
                gatt_session_id: self.session,
                characteristic_id: self.characteristic,
                value: self.value,
                write_type: self.write_type,
            },
        );
    }
}

impl OperationSpec for BeginReadDescriptor {
    type Resource = ();
    type Output = Vec<u8>;
    type Correlation = (
        ConnectionId,
        GattSessionId,
        GattCharacteristicId,
        GattDescriptorId,
    );

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.connection)
    }

    fn correlation(&self) -> Self::Correlation {
        (
            self.connection,
            self.session,
            self.characteristic,
            self.descriptor,
        )
    }

    fn decode_success(
        (connection, session, characteristic, descriptor): Self::Correlation,
        (): Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::DescriptorRead {
                connection_id,
                gatt_session_id,
                characteristic_id,
                descriptor_id,
                value,
            } if connection_id == connection
                && gatt_session_id == session
                && characteristic_id == characteristic
                && descriptor_id == descriptor =>
            {
                Some(value)
            }
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_validated_io(
            self.submission,
            self.connection,
            |actor| {
                actor.validate_descriptor_access(
                    self.connection,
                    self.session,
                    self.characteristic,
                    self.descriptor,
                )
            },
            IoKind::DescriptorRead {
                session_id: self.session,
                characteristic_id: self.characteristic,
                descriptor_id: self.descriptor,
            },
            |command_id| ReadDescriptorCommand {
                command_id,
                connection_id: self.connection,
                gatt_session_id: self.session,
                characteristic_id: self.characteristic,
                descriptor_id: self.descriptor,
            },
        );
    }
}

impl OperationSpec for BeginWriteDescriptor {
    type Resource = ();
    type Output = ();
    type Correlation = (
        ConnectionId,
        GattSessionId,
        GattCharacteristicId,
        GattDescriptorId,
    );

    fn admission_scope(&self) -> Option<ConnectionId> {
        Some(self.connection)
    }

    fn correlation(&self) -> Self::Correlation {
        (
            self.connection,
            self.session,
            self.characteristic,
            self.descriptor,
        )
    }

    fn decode_success(
        (connection, session, characteristic, descriptor): Self::Correlation,
        (): Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::DescriptorWritten {
                connection_id,
                gatt_session_id,
                characteristic_id,
                descriptor_id,
            } if connection_id == connection
                && gatt_session_id == session
                && characteristic_id == characteristic
                && descriptor_id == descriptor =>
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
                actor.validate_descriptor_access(
                    self.connection,
                    self.session,
                    self.characteristic,
                    self.descriptor,
                )
            },
            IoKind::DescriptorWrite {
                session_id: self.session,
                characteristic_id: self.characteristic,
                descriptor_id: self.descriptor,
            },
            |command_id| WriteDescriptorCommand {
                command_id,
                connection_id: self.connection,
                gatt_session_id: self.session,
                characteristic_id: self.characteristic,
                descriptor_id: self.descriptor,
                value: self.value,
            },
        );
    }
}
