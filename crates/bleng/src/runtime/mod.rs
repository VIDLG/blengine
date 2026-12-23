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

pub(super) use command::{CommandDirectory, CommandRoute, TopLevelKind};
pub(super) use lifecycle::{RuntimeLifecycle, RuntimePhase};
pub(crate) use messages::{
    BeginAdoptPlatform, BeginBond, BeginConnect, BeginDisableNotifications, BeginDisconnect,
    BeginDiscoverGatt, BeginEnableNotifications, BeginInitialize, BeginMtu, BeginPhy,
    BeginQueryDevices, BeginRead, BeginReadDescriptor, BeginRefreshGattCache, BeginRssi, BeginScan,
    BeginSetConnectionPriority, BeginStop, BeginWrite, BeginWriteDescriptor, BondAction,
    OperationSpec,
};
pub(crate) use operation::{
    ClaimedWait, CompletionProbe, OperationControl, OperationHandoff, ResultSlot,
};
pub(super) use owner::{RuntimeOwner, TaskFailure};
pub(crate) use shared::{
    AttachStart, IdGenerator, OperationSubmission, StartFailureTarget, bond_survives_disconnect,
};
