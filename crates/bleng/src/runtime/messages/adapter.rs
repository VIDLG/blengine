use bleng_core::{
    AdapterSnapshot, AdoptPlatformCommand, BluetoothUuid, ConnectionId, DeviceQueryKind,
    DeviceRecord, InitializeCommand, PeripheralId, QueryDevicesCommand,
};

use super::{BlengActor, CommandRoute, OperationSpec, TopLevelKind};
use crate::{runtime::shared::OperationSubmission, waiter::WaiterSuccess};

pub(crate) struct BeginInitialize {
    pub(crate) submission: OperationSubmission,
}

pub(crate) struct BeginQueryDevices {
    pub(crate) submission: OperationSubmission,
    pub(crate) kind: DeviceQueryKind,
    pub(crate) service_uuids: Vec<BluetoothUuid>,
}

pub(crate) struct BeginAdoptPlatform {
    pub(crate) submission: OperationSubmission,
    pub(crate) platform_id: String,
}

impl OperationSpec for BeginInitialize {
    type Resource = ();
    type Output = AdapterSnapshot;
    type Correlation = ();

    fn admission_scope(&self) -> Option<ConnectionId> {
        None
    }

    fn correlation(&self) -> Self::Correlation {}

    fn decode_success(
        (): Self::Correlation,
        (): Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::Initialized(snapshot) => Some(snapshot),
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_operation(self.submission.clone(), |actor| {
            actor.require_not_started()?;
            let command_id =
                actor.register_operation_waiter(&self.submission, CommandRoute::Initialization)?;
            actor.dispatch_command(
                &self.submission,
                command_id,
                |reservations| reservations.reserve_initialize(command_id),
                InitializeCommand { command_id },
            )
        });
    }
}

impl OperationSpec for BeginQueryDevices {
    type Resource = ();
    type Output = Vec<DeviceRecord>;
    type Correlation = ();

    fn admission_scope(&self) -> Option<ConnectionId> {
        None
    }

    fn correlation(&self) -> Self::Correlation {}

    fn decode_success(
        (): Self::Correlation,
        (): Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::DevicesListed(devices) => Some(devices),
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_top_level(self.submission, TopLevelKind::DevicesQuery, |command_id| {
            QueryDevicesCommand {
                command_id,
                kind: self.kind,
                service_uuids: self.service_uuids,
            }
        });
    }
}

impl OperationSpec for BeginAdoptPlatform {
    type Resource = ();
    type Output = PeripheralId;
    type Correlation = ();

    fn admission_scope(&self) -> Option<ConnectionId> {
        None
    }

    fn correlation(&self) -> Self::Correlation {}

    fn decode_success(
        (): Self::Correlation,
        (): Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output> {
        match success {
            WaiterSuccess::PlatformPeerAdopted(peripheral_id) => Some(peripheral_id),
            _ => None,
        }
    }

    fn handle_begin(self, actor: &mut BlengActor) {
        actor.admit_top_level(self.submission, TopLevelKind::AdoptPlatform, |command_id| {
            AdoptPlatformCommand {
                command_id,
                platform_id: self.platform_id,
            }
        });
    }
}
