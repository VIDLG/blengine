//! The one table of submitted operations this window still holds.
//!
//! A webview cannot hold a Rust capability across an `invoke`, so the adapter keeps the submission
//! and hands the window an opaque numeric id. This module is that bookkeeping and nothing else: a
//! submitted `bleng_host::PendingCommand` already answers both of a window's questions — consume the
//! terminal, request cancellation — so the table only adds the id and the lane bookkeeping.
//!
//! Nothing here invents an answer: `wait` forwards to the command's own terminal and projects it,
//! `cancel` forwards the request. The three lane-bound submissions carry what their answer came
//! with (a link-end lane, an advertisement cursor, a value lane), because a promise that resolved
//! without binding its lane would leave a window unable to hear the thing it just started.
//!
//! The numbers are per-window and meaningless after a reload, exactly like the RN handles are
//! meaningless after a JS runtime restart.

use std::sync::Arc;

use async_trait::async_trait;
use bleng_host::{
    CancelOutcome, ConnectOperation, ConnectionLane, EnableNotificationsOperation,
    NotificationDelivery, OperationTerminal, PendingCommand, PendingOperation, ScanHandle,
};
use bleng_protocol::OperationKindDto;
use serde_json::Value;

use crate::error::Failure;
use crate::models::Project;

/// What one submitted operation can still do.
///
/// Deliberately just the two exits: `wait` consumes the single terminal, `cancel` only *requests*
/// cancellation. There is no third verb here.
#[async_trait]
pub(crate) trait Pending: Send + Sync {
    /// Consumes the terminal and projects it for the window.
    async fn wait(&self, timeout_ms: u64) -> Result<Value, Failure>;

    /// Requests cancellation. The terminal still follows; nothing is rolled back.
    async fn cancel(&self) -> Result<CancelOutcome, Failure>;
}

/// The host's own submission, erased to the two exits — no wrapper type, no second identity.
///
/// The projection is the only thing this layer decides: the submission already fixed the concrete
/// operation, so `O::Output` is projected by the call site that knew the type.
#[async_trait]
impl<O> Pending for PendingCommand<O>
where
    O: OperationTerminal + PendingOperation + 'static,
    O::Output: Project,
{
    async fn wait(&self, timeout_ms: u64) -> Result<Value, Failure> {
        let output = PendingCommand::wait(self, timeout_ms)
            .await
            .map_err(|error| Failure::terminal(self.kind(), error))?;
        output
            .project()
            .map_err(|error| Failure::encode_failed(self.kind(), error))
    }

    async fn cancel(&self) -> Result<CancelOutcome, Failure> {
        PendingCommand::cancel(self)
            .await
            .map_err(|error| Failure::terminal(self.kind(), error))
    }
}

/// One submission as the window's cancel path sees it: the wire name and the two exits.
#[derive(Clone)]
pub(crate) struct OperationEntry {
    pub(crate) kind: OperationKindDto,
    pub(crate) pending: Arc<dyn Pending>,
}

impl OperationEntry {
    pub(crate) fn new<O>(command: Arc<PendingCommand<O>>) -> Self
    where
        O: OperationTerminal + PendingOperation + 'static,
        O::Output: Project,
    {
        Self {
            kind: command.kind(),
            pending: command,
        }
    }
}

/// Everything one window still holds for a submitted operation.
///
/// The variant is what `wait_operation` is allowed to answer: only the ones whose whole answer is
/// their own terminal. A lane-bound submission is answered by its own `wait_*`, which is also where
/// the lane gets installed — so a window cannot end up with a connect that has no end lane.
///
/// `Clone` is the point: a `wait_*` clones one of these out of the table, awaits outside the lock,
/// and only then spends the id — so `cancel_operation` can still reach the operation while its own
/// wait is in flight.
#[derive(Clone)]
pub(crate) enum Submitted {
    /// A plain request/response: `wait_operation` answers it.
    Plain(OperationEntry),
    /// A connect, with the link-end lane it was submitted with.
    Connect {
        entry: OperationEntry,
        command: Arc<PendingCommand<ConnectOperation>>,
        lane: Arc<ConnectionLane>,
    },
    /// A scan start, with the advertisement cursor it was submitted with. `bounded` is the
    /// `millis` the caller asked the plugin to stop the scan with, applied once the start is
    /// confirmed.
    ScanStart {
        entry: OperationEntry,
        handle: Arc<ScanHandle>,
        bounded: Option<u64>,
    },
    /// A subscription enable, with the value lane it was submitted with.
    Subscription {
        entry: OperationEntry,
        command: Arc<PendingCommand<EnableNotificationsOperation>>,
        delivery: Arc<NotificationDelivery>,
    },
}

impl Submitted {
    pub(crate) fn entry(&self) -> &OperationEntry {
        match self {
            Self::Plain(entry)
            | Self::Connect { entry, .. }
            | Self::ScanStart { entry, .. }
            | Self::Subscription { entry, .. } => entry,
        }
    }

    /// The wire's name for this submission, for a refusal that says which verb to use instead.
    pub(crate) fn kind(&self) -> OperationKindDto {
        self.entry().kind
    }
}
