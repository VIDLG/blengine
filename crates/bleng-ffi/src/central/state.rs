//! Lifecycle state records for [`Central`].

use std::sync::{Arc, Mutex, Weak};

use bleng::Bleng;
use bleng_core::BleBackend;
use tokio::sync::watch;

use super::rollback::AssemblyBackend;
use super::{CentralFfiError, ForeignOwnerStart, ForeignResourceCount};

pub(super) type RollbackResult = Option<Result<(), String>>;
pub(super) type CreatedDisposalResult = Option<Result<Vec<ForeignResourceCount>, CentralFfiError>>;
pub(super) type ShutdownInFlightHandle = (Arc<Mutex<InFlightShutdown>>, Arc<watch::Sender<bool>>);

#[derive(Clone)]
pub(crate) enum PendingDisposal {
    Flag(watch::Receiver<bool>),
    Created(watch::Receiver<CreatedDisposalResult>),
}

impl PendingDisposal {
    pub(super) async fn wait(self) {
        match self {
            Self::Flag(mut rx) => {
                let _ = rx.wait_for(|done| *done).await;
            }
            Self::Created(mut rx) => {
                let _ = rx.wait_for(|res| res.is_some()).await;
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct InFlightStart {
    /// Weak reference so normal failure/drop immediately triggers `AssemblyBackend::drop`, while
    /// an abandoned foreign `RustFuture` (still pinning its strong `Arc`) can be force-disposed.
    pub(super) backend: Option<Weak<AssemblyBackend>>,
    pub(super) bleng: Option<Arc<Bleng>>,
    pub(super) rollback_done: Option<watch::Receiver<RollbackResult>>,
    pub(super) force_retired: bool,
}

pub(crate) struct InFlightShutdown {
    pub(super) bleng: Option<Arc<Bleng>>,
    pub(super) backend: Option<Weak<AssemblyBackend>>,
    pub(super) rollback_done: Option<watch::Receiver<RollbackResult>>,
    pub(super) disposal_done: Option<watch::Receiver<CreatedDisposalResult>>,
    pub(super) settled: watch::Receiver<bool>,
    pub(super) settled_tx: Arc<watch::Sender<bool>>,
    pub(super) force_retired: bool,
}

impl InFlightShutdown {
    pub(super) fn new(
        bleng: Option<Arc<Bleng>>,
        backend: Option<Weak<AssemblyBackend>>,
        rollback_done: Option<watch::Receiver<RollbackResult>>,
        disposal_done: Option<watch::Receiver<CreatedDisposalResult>>,
    ) -> (Arc<Mutex<Self>>, Arc<watch::Sender<bool>>) {
        let (settled_tx, settled_rx) = watch::channel(false);
        let settled_tx = Arc::new(settled_tx);
        let state = Arc::new(Mutex::new(Self {
            bleng,
            backend,
            rollback_done,
            disposal_done,
            settled: settled_rx,
            settled_tx: Arc::clone(&settled_tx),
            force_retired: false,
        }));
        (state, settled_tx)
    }
}

pub(crate) enum CentralState {
    Created {
        backend: Arc<dyn BleBackend>,
    },
    Starting {
        in_flight: Arc<Mutex<InFlightStart>>,
    },
    Running {
        bleng: Arc<Bleng>,
        start_receipt: ForeignOwnerStart,
    },
    ShuttingDown {
        in_flight: Arc<Mutex<InFlightShutdown>>,
    },
    Closed {
        // The projected receipt cannot reconstruct structured errors on repeat shutdown.
        error: Option<CentralFfiError>,
        /// Signalled once any background abort/disposal thread finishes releasing native leases.
        pending_disposal: Option<PendingDisposal>,
    },
}

pub(super) enum RetireTarget {
    AlreadyClosed {
        error: Option<CentralFfiError>,
        pending_disposal: Option<PendingDisposal>,
    },
    Created {
        backend: Arc<dyn BleBackend>,
        in_flight: Arc<Mutex<InFlightShutdown>>,
        settled_tx: Arc<watch::Sender<bool>>,
        disposal_tx: watch::Sender<CreatedDisposalResult>,
        disposal_rx: watch::Receiver<CreatedDisposalResult>,
    },
    Running {
        bleng: Arc<Bleng>,
        in_flight: Arc<Mutex<InFlightShutdown>>,
        settled_tx: Arc<watch::Sender<bool>>,
    },
}

impl CentralState {
    pub(super) fn is_active(&self) -> bool {
        matches!(self, Self::Running { .. })
    }

    pub(super) fn is_retirable_for_hold(&self) -> bool {
        matches!(
            self,
            Self::Created { .. } | Self::Starting { .. } | Self::Running { .. }
        )
    }

    /// Returns `Some(Ok(()))` when closed cleanly with no pending background disposal barrier,
    /// `Some(Err(()))` when closed with an error and no pending barrier, or `None` when still
    /// active or awaiting a background disposal barrier.
    pub(super) fn settled_close_outcome(&self) -> Option<Result<(), ()>> {
        match self {
            Self::Closed {
                error,
                pending_disposal: None,
            } => Some(if error.is_none() { Ok(()) } else { Err(()) }),
            _ => None,
        }
    }

    pub(super) fn active_start(&self) -> Option<ForeignOwnerStart> {
        match self {
            Self::Running { start_receipt, .. } => Some(start_receipt.clone()),
            _ => None,
        }
    }

    pub(super) fn claim_retirement(&mut self) -> Option<RetireTarget> {
        match &*self {
            Self::Closed {
                error,
                pending_disposal,
            } => Some(RetireTarget::AlreadyClosed {
                error: error.clone(),
                pending_disposal: pending_disposal.clone(),
            }),
            Self::Starting { .. } | Self::ShuttingDown { .. } => None,
            Self::Created { backend } => {
                let backend = Arc::clone(backend);
                let (disposal_tx, disposal_rx) = watch::channel(None);
                let (in_flight, settled_tx) =
                    InFlightShutdown::new(None, None, None, Some(disposal_rx.clone()));
                *self = Self::ShuttingDown {
                    in_flight: Arc::clone(&in_flight),
                };
                Some(RetireTarget::Created {
                    backend,
                    in_flight,
                    settled_tx,
                    disposal_tx,
                    disposal_rx,
                })
            }
            Self::Running { bleng, .. } => {
                let bleng = Arc::clone(bleng);
                let (in_flight, settled_tx) =
                    InFlightShutdown::new(Some(Arc::clone(&bleng)), None, None, None);
                *self = Self::ShuttingDown {
                    in_flight: Arc::clone(&in_flight),
                };
                Some(RetireTarget::Running {
                    bleng,
                    in_flight,
                    settled_tx,
                })
            }
        }
    }
}
