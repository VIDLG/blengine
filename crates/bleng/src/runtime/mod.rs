//! Private runtime behind the public [`crate::Bleng`] facade.

mod actor;
mod backend_port;
mod command;
mod lifecycle;
mod messages;
mod operation;
mod owner;
mod reservations;
mod shared;

use actor::BlengActor;
pub(super) use backend_port::{AssemblyError, BackendPort, IngressPermits};
use bleng_core::BleEvent;

pub(super) use command::{CommandDirectory, CommandRoute, TopLevelKind};
pub(super) use lifecycle::{RuntimeLifecycle, RuntimePhase};
pub(crate) use messages::{
    BeginAdoptPlatform, BeginBond, BeginConnect, BeginDisableNotifications, BeginDisconnect,
    BeginDiscoverGatt, BeginEnableNotifications, BeginInitialize, BeginMtu, BeginPhy,
    BeginQueryDevices, BeginRead, BeginReadDescriptor, BeginRefreshGattCache, BeginRssi, BeginScan,
    BeginSetConnectionPriority, BeginStop, BeginWrite, BeginWriteDescriptor, BondAction,
    OperationSpec,
};
pub(crate) use operation::{CompletionProbe, OperationControl, OperationHandoff, ResultSlot};
pub(super) use owner::{RuntimeOwner, TaskFailure};
pub(crate) use shared::{
    AttachStart, IdGenerator, OperationSubmission, StartFailureTarget, bond_survives_disconnect,
};

/// Ingress and deferred publication reserve capacity for the same control evidence.
fn is_high_rate_data_event(event: &BleEvent) -> bool {
    matches!(
        event,
        BleEvent::AdvertisementObserved { .. } | BleEvent::NotificationReceived { .. }
    )
}
