//! Actor mailbox protocol: command requests, asynchronous inputs, and waiter control.

use std::sync::Arc;

use bleng_core::{CommandDispatchError, CommandId};
use tokio::sync::{OwnedSemaphorePermit, oneshot};

use crate::waiter::{WaiterError, WaiterSuccess};

use super::{CommandRoute, TopLevelKind, actor::BlengActor, reservations::CancellationStart};

mod adapter;
mod connection;
mod io;
mod scan;
mod subscription;

pub(crate) use adapter::{BeginAdoptPlatform, BeginInitialize, BeginQueryDevices};
pub(crate) use connection::{
    BeginBond, BeginConnect, BeginDisconnect, BeginDiscoverGatt, BeginMtu, BeginPhy,
    BeginRefreshGattCache, BeginRssi, BeginSetConnectionPriority, BondAction,
};
pub(crate) use io::{BeginRead, BeginReadDescriptor, BeginWrite, BeginWriteDescriptor};
pub(crate) use scan::{BeginScan, BeginStop};
pub(crate) use subscription::{BeginDisableNotifications, BeginEnableNotifications};

/// Ties a submitted request to its actor-allocated resource and typed success.
pub(crate) trait OperationSpec: Send + 'static {
    /// Actor-allocated ID, or `()` for commands creating no resource.
    type Resource: Send + Sync + Copy + 'static;
    type Output: Send + 'static;
    type Correlation: Send + 'static;

    fn correlation(&self) -> Self::Correlation;

    /// Checks the success variant and identities, then moves out its payload.
    fn decode_success(
        correlation: Self::Correlation,
        resource: Self::Resource,
        success: WaiterSuccess,
    ) -> Option<Self::Output>;

    /// Executes synchronous validation, waiter registration, reservation, and background dispatch.
    fn handle_begin(self, actor: &mut BlengActor);

    /// The connection this submission is ordered behind, if any.
    ///
    /// Required without a default so every operation explicitly chooses whether same-connection
    /// submissions park behind an unanswered dispatch.
    fn admission_scope(&self) -> Option<bleng_core::ConnectionId>;

    /// Whether caller cancellation may withdraw this operation while parked or in flight.
    /// Disconnect is the teardown authority and cannot be cancelled.
    fn is_cancellable() -> bool {
        true
    }
}

/// One submission as it crosses the inbox: its identity, ordering scope, cancellation hook, and
/// admission closure.
pub(crate) struct BeginItem {
    pub(crate) command_id: CommandId,
    pub(crate) scope: Option<bleng_core::ConnectionId>,
    pub(crate) cancellable: bool,
    pub(crate) cancel: Box<dyn FnOnce() -> bool + Send>,
    pub(crate) run: Box<dyn FnOnce(&mut BlengActor) + Send>,
}

/// Items placed in the actor's single FIFO inbox.
///
/// Using one FIFO preserves exact causality between synchronous callbacks pushed during native
/// `dispatch(gate)` (`InboxItem::Ingress`) and the subsequent dispatch result (`InboxItem::Internal`),
/// while submissions, cancellation requests and ingress have independent permit pools.
pub(crate) enum InboxItem {
    Begin(BeginItem, Arc<OwnedSemaphorePermit>),
    WithdrawParked(Arc<OwnedSemaphorePermit>),
    RequestCancellation {
        command_id: CommandId,
        reply: oneshot::Sender<Result<CancellationStart, WaiterError>>,
        permit: OwnedSemaphorePermit,
    },
    Ingress(bleng_core::BleEvent, OwnedSemaphorePermit),
    Internal(InternalCompletion),
    #[cfg(test)]
    Test(super::actor::TestActorFn),
}

/// Internal completion acknowledgements delivered on the single FIFO inbox.
pub(crate) enum InternalCompletion {
    DispatchResolved(DispatchResolved),
    CancellationResolved(CancellationResolved),
}

/// Native dispatch acknowledgement delivered back to the actor.
pub(crate) struct DispatchResolved {
    pub(crate) id: CommandId,
    pub(crate) result: Result<(), CommandDispatchError>,
}

/// Native cancellation acknowledgement returned to the actor.
pub(crate) struct CancellationResolved {
    pub(crate) id: CommandId,
    pub(crate) result: Result<bleng_core::CancelOutcome, WaiterError>,
}

#[cfg(test)]
#[path = "../tests/operation_results.rs"]
mod operation_result_tests;
