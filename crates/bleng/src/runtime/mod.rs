//! Private per-owner runtime used by the public `facade` module.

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
    BeginDiscoverGatt, BeginEnableNotifications, BeginInitialize, BeginMtu, BeginQueryDevices,
    BeginRead, BeginReadDescriptor, BeginRefreshGattCache, BeginRssi, BeginScan,
    BeginSetConnectionPriority, BeginStop, BeginWrite, BeginWriteDescriptor, BondAction,
    OperationSpec,
};
pub(crate) use operation::{CompletionProbe, OperationControl, OperationHandoff, ResultSlot};
pub(super) use owner::{RuntimeOwner, TaskFailure};
pub(crate) use shared::{OperationSubmission, StartFailureTarget};
