//! Cross-reservation invariants exercised through the collection API.
//! Subscription-local tests are mounted by subscription.rs in its own privacy boundary.

use bleng_core::{
    BondState, CommandId, ConnectionId, GattCharacteristicId, GattDescriptorId, GattSessionId,
    PeripheralId,
};

use crate::waiter::WaiterError;

pub(in crate::runtime) use super::cancellation::CancellationReceiver;
use super::{
    ConnectionReservations, InitializationState, IoKind, ReservationCoordinator, ScanState,
};

impl ReservationCoordinator {
    pub(in crate::runtime) fn test_initialization(&mut self) -> &mut InitializationState {
        &mut self.initialization
    }

    pub(in crate::runtime) fn test_scan(&mut self) -> &mut ScanState {
        &mut self.scan
    }

    pub(in crate::runtime) fn test_connections(&mut self) -> &mut ConnectionReservations {
        &mut self.connections
    }

    pub(in crate::runtime) fn validate_rssi(
        &self,
        connection_id: ConnectionId,
    ) -> Result<PeripheralId, WaiterError> {
        self.validate_connection_io(connection_id)
    }

    pub(in crate::runtime) fn reserve_rssi(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
    ) {
        self.reserve_io(peripheral_id, command_id, IoKind::Rssi);
    }

    pub(in crate::runtime) fn reserve_mtu(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
    ) {
        self.reserve_io(peripheral_id, command_id, IoKind::Mtu);
    }

    pub(in crate::runtime) fn reserve_phy(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
    ) {
        self.reserve_io(peripheral_id, command_id, IoKind::Phy);
    }

    pub(in crate::runtime) fn reserve_set_connection_priority(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
    ) {
        self.reserve_io(peripheral_id, command_id, IoKind::Priority);
    }

    pub(in crate::runtime) fn reserve_create_bond(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
    ) {
        self.reserve_io(peripheral_id, command_id, IoKind::Bond(BondState::Bonded));
    }

    pub(in crate::runtime) fn reserve_remove_bond(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
    ) {
        self.reserve_io(peripheral_id, command_id, IoKind::Bond(BondState::None));
    }

    pub(in crate::runtime) fn reserve_refresh_gatt_cache(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
    ) {
        self.reserve_io(peripheral_id, command_id, IoKind::Refresh);
    }

    pub(in crate::runtime) fn reserve_read(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
    ) {
        self.reserve_io(
            peripheral_id,
            command_id,
            IoKind::Read {
                session_id,
                characteristic_id,
            },
        );
    }

    pub(in crate::runtime) fn reserve_write(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
    ) {
        self.reserve_io(
            peripheral_id,
            command_id,
            IoKind::Write {
                session_id,
                characteristic_id,
            },
        );
    }

    pub(in crate::runtime) fn reserve_descriptor_read(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
        descriptor_id: GattDescriptorId,
    ) {
        self.reserve_io(
            peripheral_id,
            command_id,
            IoKind::DescriptorRead {
                session_id,
                characteristic_id,
                descriptor_id,
            },
        );
    }

    pub(in crate::runtime) fn reserve_descriptor_write(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
        descriptor_id: GattDescriptorId,
    ) {
        self.reserve_io(
            peripheral_id,
            command_id,
            IoKind::DescriptorWrite {
                session_id,
                characteristic_id,
                descriptor_id,
            },
        );
    }
}

impl ConnectionReservations {
    pub(in crate::runtime) fn validate_rssi(
        &self,
        connection_id: ConnectionId,
    ) -> Result<PeripheralId, WaiterError> {
        self.validate_connection_io(connection_id)
    }

    pub(in crate::runtime) fn validate_create_bond(
        &self,
        connection_id: ConnectionId,
    ) -> Result<PeripheralId, WaiterError> {
        self.validate_connection_io(connection_id)
    }

    pub(in crate::runtime) fn reserve_rssi(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
    ) {
        self.reserve_io(peripheral_id, command_id, IoKind::Rssi);
    }

    pub(in crate::runtime) fn reserve_create_bond(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
    ) {
        self.reserve_io(peripheral_id, command_id, IoKind::Bond(BondState::Bonded));
    }

    pub(in crate::runtime) fn reserve_read(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
    ) {
        self.reserve_io(
            peripheral_id,
            command_id,
            IoKind::Read {
                session_id,
                characteristic_id,
            },
        );
    }

    pub(in crate::runtime) fn reserve_write(
        &mut self,
        peripheral_id: PeripheralId,
        command_id: CommandId,
        session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
    ) {
        self.reserve_io(
            peripheral_id,
            command_id,
            IoKind::Write {
                session_id,
                characteristic_id,
            },
        );
    }
}

mod connections;
mod coordination;
