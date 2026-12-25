//! One bond command's own progress, observed on the owner's single actor event dispatch.

use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, Ordering},
};

use bleng_core::{
    BleEvent, BleEventError, BondState, CommandId, ConnectionId, ConnectionState,
    ConnectionStateResult,
};
use tokio::sync::Notify;

use super::{RetainedLaneError, pull_guard::PullGuard};
use crate::BondOperation;

/// A bond has at most a handful of platform states; a larger queue means the consumer stopped
/// pulling, and the lane ends rather than growing without bound.
pub const MAX_BOND_STATES: usize = 8;

/// The original bond operation plus the progress lane registered before it was submitted.
pub struct BondHandoff {
    pub operation: Arc<BondOperation>,
    pub lane: Arc<BondProgressDelivery>,
}

/// Why a progress lane ended. The end is retained and may be read repeatedly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BondProgressEnd {
    Terminal,
    StartFailed,
    Overflow,
    OwnerRetired,
    ConnectionLost,
}

/// One step read from a bond progress lane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BondProgressStep {
    State { state: BondState, ended: bool },
    End(BondProgressEnd),
    Failed(BleEventError),
}

#[derive(Debug, Default)]
struct ProgressState {
    states: VecDeque<(BondState, bool)>,
    retained: Option<Retained>,
}

#[derive(Debug, Clone)]
enum Retained {
    End(BondProgressEnd),
    Failed(BleEventError),
    Unavailable,
}

/// One owner/command-bound progress endpoint.
pub struct BondProgressDelivery {
    command_id: CommandId,
    connection: ConnectionId,
    success_state: BondState,
    state: Mutex<ProgressState>,
    changed: Notify,
    pulling: AtomicBool,
    start_failed: AtomicBool,
}

impl std::fmt::Debug for BondProgressDelivery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BondProgressDelivery")
            .field("command_id", &self.command_id)
            .field("connection", &self.connection)
            .field("state", &self.state)
            .field("pulling", &self.pulling)
            .field("start_failed", &self.start_failed)
            .finish()
    }
}

impl crate::runtime::StartFailureTarget for BondProgressDelivery {
    fn mark_start_failed(&self) {
        self.start_failed.store(true, Ordering::Release);
        self.changed.notify_one();
    }

    fn observes_command_completed(&self) -> bool {
        true
    }
}

impl BondProgressDelivery {
    pub(crate) fn new(
        command_id: CommandId,
        connection: ConnectionId,
        success_state: BondState,
    ) -> Self {
        Self {
            command_id,
            connection,
            success_state,
            state: Mutex::new(ProgressState::default()),
            changed: Notify::new(),
            pulling: AtomicBool::new(false),
            start_failed: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ProgressState> {
        self.state.lock().unwrap_or_else(|poisoned| {
            let mut state = poisoned.into_inner();
            state.states.clear();
            if state.retained.is_none() {
                state.retained = Some(Retained::Unavailable);
            }
            self.changed.notify_one();
            state
        })
    }

    /// Offers one canonical event. Only this lane's own command and connection are accepted.
    pub(crate) fn offer(&self, event: &BleEvent) {
        let mut state = self.lock();
        if state.retained.is_some() {
            return;
        }
        match event {
            BleEvent::BondStateChanged {
                command_id,
                connection_id,
                state: bond,
            } if command_id.is_some_and(|id| id == self.command_id)
                && *connection_id == self.connection =>
            {
                if state.states.len() >= MAX_BOND_STATES {
                    state.states.clear();
                    state.retained = Some(Retained::End(BondProgressEnd::Overflow));
                } else {
                    let ended = *bond == self.success_state;
                    state.states.push_back((*bond, ended));
                    if ended {
                        state.retained = Some(Retained::End(BondProgressEnd::Terminal));
                    }
                }
            }
            BleEvent::CommandCompleted {
                command_id,
                error: Some(error),
            } if *command_id == self.command_id => {
                // Preserve any already-queued progress states (e.g. `Bonding`) so callers observe
                // progress in order before seeing the terminal command failure.
                state.retained = Some(Retained::Failed(error.clone()));
            }
            BleEvent::ConnectionStateChanged {
                connection_id,
                result,
                ..
            } if *connection_id == self.connection
                && !crate::runtime::bond_survives_disconnect(self.success_state)
                && matches!(
                    result,
                    ConnectionStateResult::Err { .. }
                        | ConnectionStateResult::Ok {
                            state: ConnectionState::Disconnected
                        }
                ) =>
            {
                let end = if self.start_failed.load(Ordering::Acquire) {
                    BondProgressEnd::StartFailed
                } else {
                    BondProgressEnd::ConnectionLost
                };
                state.retained = Some(Retained::End(end));
            }
            _ => return,
        }
        drop(state);
        self.changed.notify_one();
    }

    /// The owner retired: this lane cannot outlive it.
    pub(crate) fn close(&self) {
        let mut state = self.lock();
        if state.retained.is_none() {
            let end = if self.start_failed.load(Ordering::Acquire) {
                BondProgressEnd::StartFailed
            } else {
                BondProgressEnd::OwnerRetired
            };
            state.retained = Some(Retained::End(end));
        }
        drop(state);
        self.changed.notify_one();
    }

    pub(crate) fn fail_unavailable(&self) {
        let mut state = self.lock();
        if state.retained.is_none() {
            state.states.clear();
            state.retained = Some(Retained::Unavailable);
        }
        drop(state);
        self.changed.notify_one();
    }

    /// Cancel-safe pending pull. Dropping this future never cancels the bond.
    pub async fn next_state(&self) -> Result<BondProgressStep, RetainedLaneError> {
        let Some(_pull) = PullGuard::acquire(&self.pulling) else {
            return Err(RetainedLaneError::Pending);
        };
        loop {
            let changed = self.changed.notified();
            {
                let mut state = self.lock();
                if let Some((bond, ended)) = state.states.pop_front() {
                    return Ok(BondProgressStep::State { state: bond, ended });
                }
                if let Some(retained) = &state.retained {
                    return match retained {
                        Retained::End(end) => Ok(BondProgressStep::End(*end)),
                        Retained::Failed(error) => Ok(BondProgressStep::Failed(error.clone())),
                        Retained::Unavailable => Err(RetainedLaneError::Unavailable),
                    };
                }
                if self.start_failed.load(Ordering::Acquire) {
                    state.retained = Some(Retained::End(BondProgressEnd::StartFailed));
                    return Ok(BondProgressStep::End(BondProgressEnd::StartFailed));
                }
            }
            changed.await;
        }
    }
}

#[cfg(test)]
#[path = "bond_tests.rs"]
mod tests;
