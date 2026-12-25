//! The one table of submitted operations this window still holds.

use std::sync::Arc;

use async_trait::async_trait;
use bleng::lanes::{ConnectionLane, NotificationDelivery, ScanDelivery};
use bleng::{
    CancelHandle, CancelOutcome, ConnectOperation, DisableNotificationsOperation,
    EnableNotificationsOperation, Operation, StartScanOperation, StopScanOperation,
};
use bleng_core::{OperationKind, ScanSessionId};
use serde_json::Value;

use crate::error::{Failure, FailureExt};
use crate::host::ScanTimer;
use crate::views::Project;

/// Type-erased terminal view of one plain submitted [`Operation`] for `wait_operation`.
#[async_trait]
pub(crate) trait Pending: Send + Sync {
    fn cancel_handle(&self) -> CancelHandle;
    async fn wait(&self, timeout_ms: u64) -> Result<Value, Failure>;
}

#[async_trait]
impl<T> Pending for Operation<T>
where
    T: Project + Send + 'static,
{
    fn cancel_handle(&self) -> CancelHandle {
        Operation::cancel_handle(self)
    }

    async fn wait(&self, timeout_ms: u64) -> Result<Value, Failure> {
        let output = Operation::wait(self, timeout_ms)
            .await
            .map_err(|error| Failure::terminal(Operation::kind(self), error))?;
        output
            .project()
            .map_err(|error| Failure::encode_failed(Operation::kind(self), error))
    }
}

/// What one subscription enable was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SubscriptionTarget {
    pub(crate) connection: u64,
    pub(crate) session: u64,
    pub(crate) characteristic: u64,
}

/// The timer follows the delivery lane from its pending slot into the installed scan.
pub(crate) struct ScanStartSubmission {
    pub(crate) command: Arc<StartScanOperation>,
    pub(crate) delivery: Arc<ScanDelivery>,
    pub(crate) timer: Option<Arc<ScanTimer>>,
}

/// Everything an enable's typed wait installs.
pub(crate) struct SubscriptionEnable {
    pub(crate) command: Arc<EnableNotificationsOperation>,
    pub(crate) delivery: Arc<NotificationDelivery>,
    pub(crate) target: SubscriptionTarget,
}

/// Extra host-side bookkeeping to settle once a generic `wait_operation` completes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GenericCompletion {
    Plain,
    DisableSubscription(u64),
    StopScan(ScanSessionId),
}

/// Extracted payload for `wait_operation`, checked before reserving a wait epoch.
pub(crate) enum GenericWait {
    DiscoverGatt {
        command: Arc<bleng::DiscoverGattOperation>,
        validity: bleng::lanes::GattSessionValidity,
    },
    RefreshGatt {
        command: Arc<bleng::RefreshGattCacheOperation>,
        connection: u64,
        session: Option<u64>,
    },
    Pending {
        pending: Arc<dyn Pending>,
        completion: GenericCompletion,
    },
}

/// Everything one window still holds for a submitted operation.
#[derive(Clone)]
pub(crate) enum Submitted {
    Plain(Arc<dyn Pending>),
    DiscoverGatt {
        command: Arc<bleng::DiscoverGattOperation>,
        validity: bleng::lanes::GattSessionValidity,
    },
    RefreshGatt {
        command: Arc<bleng::RefreshGattCacheOperation>,
        connection: u64,
        session: Option<u64>,
    },
    Connect {
        command: Arc<ConnectOperation>,
        lane: Arc<ConnectionLane>,
    },
    ScanStart {
        command: Arc<StartScanOperation>,
        delivery: Arc<ScanDelivery>,
        timer: Option<Arc<ScanTimer>>,
    },
    StopScan {
        command: Arc<StopScanOperation>,
        session: ScanSessionId,
    },
    EnableSubscription {
        command: Arc<EnableNotificationsOperation>,
        delivery: Arc<NotificationDelivery>,
        target: SubscriptionTarget,
    },
    DisableSubscription {
        command: Arc<DisableNotificationsOperation>,
        subscription: u64,
    },
}

impl Submitted {
    pub(crate) fn plain<T>(command: Arc<Operation<T>>) -> Self
    where
        T: Project + Send + 'static,
    {
        Self::Plain(command)
    }

    pub(crate) async fn cancel(&self) -> Result<CancelOutcome, Failure> {
        let handle = self.cancel_handle();
        let kind = handle.kind();
        handle
            .cancel()
            .await
            .map_err(|error| Failure::terminal(kind, error))
    }

    pub(crate) fn into_generic_wait(self) -> Result<GenericWait, OperationKind> {
        match self {
            Self::Plain(pending) => Ok(GenericWait::Pending {
                pending,
                completion: GenericCompletion::Plain,
            }),
            Self::DiscoverGatt { command, validity } => {
                Ok(GenericWait::DiscoverGatt { command, validity })
            }
            Self::RefreshGatt {
                command,
                connection,
                session,
            } => Ok(GenericWait::RefreshGatt {
                command,
                connection,
                session,
            }),
            Self::DisableSubscription {
                command,
                subscription,
            } => Ok(GenericWait::Pending {
                pending: command,
                completion: GenericCompletion::DisableSubscription(subscription),
            }),
            Self::StopScan { command, session } => Ok(GenericWait::Pending {
                pending: command,
                completion: GenericCompletion::StopScan(session),
            }),
            other => Err(other.kind()),
        }
    }

    pub(crate) fn into_connect(
        self,
    ) -> Result<(Arc<ConnectOperation>, Arc<ConnectionLane>), OperationKind> {
        match self {
            Self::Connect { command, lane } => Ok((command, lane)),
            other => Err(other.kind()),
        }
    }

    pub(crate) fn into_scan_start(self) -> Result<ScanStartSubmission, OperationKind> {
        match self {
            Self::ScanStart {
                command,
                delivery,
                timer,
            } => Ok(ScanStartSubmission {
                command,
                delivery,
                timer,
            }),
            other => Err(other.kind()),
        }
    }

    pub(crate) fn into_enable_subscription(self) -> Result<SubscriptionEnable, OperationKind> {
        match self {
            Self::EnableSubscription {
                command,
                delivery,
                target,
            } => Ok(SubscriptionEnable {
                command,
                delivery,
                target,
            }),
            other => Err(other.kind()),
        }
    }

    fn cancel_handle(&self) -> CancelHandle {
        match self {
            Self::Plain(pending) => pending.cancel_handle(),
            Self::DiscoverGatt { command, .. } => command.cancel_handle(),
            Self::RefreshGatt { command, .. } => command.cancel_handle(),
            Self::Connect { command, .. } => command.cancel_handle(),
            Self::ScanStart { command, .. } => command.cancel_handle(),
            Self::StopScan { command, .. } => command.cancel_handle(),
            Self::EnableSubscription { command, .. } => command.cancel_handle(),
            Self::DisableSubscription { command, .. } => command.cancel_handle(),
        }
    }

    fn kind(&self) -> OperationKind {
        self.cancel_handle().kind()
    }
}
