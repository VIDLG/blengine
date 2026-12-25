//! One connection's own end, observed on the owner's single actor event dispatch.
//!
//! A link has exactly one terminal, and it is a *retained* fact rather than a consumable receipt:
//! reading it twice returns it twice, so a consumer that starts observing late — or that was busy
//! when the link ended — can still learn what happened. Exactly-once belongs to the connect result,
//! which is a different fact with a different owner.

use std::sync::{Arc, Mutex, MutexGuard, atomic::AtomicBool};

use bleng_core::ConnectionEndReason;
use bleng_core::{
    BleEvent, BleEventError, CommandId, ConnectionId, ConnectionState, ConnectionStateResult,
};
use tokio::sync::Notify;

use super::{RetainedLaneError, pull_guard::PullGuard};
use crate::ConnectOperation;

/// The original connect operation plus the lane registered before it was submitted.
pub struct ConnectionHandoff {
    pub operation: Arc<ConnectOperation>,
    pub lane: Arc<ConnectionLane>,
}

/// The one terminal this lane retained. `error` is the platform's own report, when it gave one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionEnd {
    pub reason: ConnectionEndReason,
    pub error: Option<BleEventError>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    Connecting,
    ConnectFailed,
    Linked(ConnectionId),
    Ended(ConnectionEnd),
    Closed,
}

#[derive(Debug)]
struct LaneState {
    phase: Phase,
    operator_disconnect: Option<ConnectionId>,
    failed_operator_disconnect: Option<(ConnectionId, CommandId)>,
}

/// One owner/connection-bound end observation endpoint.
pub struct ConnectionLane {
    connect_command_id: CommandId,
    state: Mutex<LaneState>,
    changed: Notify,
    pulling: AtomicBool,
}

impl std::fmt::Debug for ConnectionLane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectionLane")
            .field("connect_command_id", &self.connect_command_id)
            .field("state", &self.state)
            .field("pulling", &self.pulling)
            .finish()
    }
}

impl ConnectionLane {
    pub(crate) fn new(connect_command_id: CommandId) -> Self {
        Self {
            connect_command_id,
            state: Mutex::new(LaneState {
                phase: Phase::Connecting,
                operator_disconnect: None,
                failed_operator_disconnect: None,
            }),
            changed: Notify::new(),
            pulling: AtomicBool::new(false),
        }
    }

    /// Whether this lane currently knows the link is up.
    pub fn is_connected(&self) -> bool {
        matches!(self.lock().phase, Phase::Linked(_))
    }

    fn lock(&self) -> MutexGuard<'_, LaneState> {
        self.state.lock().unwrap_or_else(|poisoned| {
            let mut state = poisoned.into_inner();
            if !matches!(state.phase, Phase::Ended(_) | Phase::Closed) {
                state.phase = Phase::Closed;
            }
            self.changed.notify_one();
            state
        })
    }

    /// Offers one canonical event. Only this lane's own connect and connection are accepted.
    pub(crate) fn offer(&self, event: &BleEvent) {
        let BleEvent::ConnectionStateChanged {
            command_id,
            connection_id,
            result,
        } = event
        else {
            return;
        };
        let mut state = self.lock();
        let operator_disconnect_expected = state.operator_disconnect == Some(*connection_id)
            || (*command_id)
                .is_some_and(|cmd| state.failed_operator_disconnect == Some((*connection_id, cmd)));
        let next = transition(
            &state.phase,
            *command_id == Some(self.connect_command_id),
            *connection_id,
            result,
            operator_disconnect_expected,
        );
        let Some(next) = next else { return };
        if !matches!(next, Phase::Linked(linked) if state.operator_disconnect == Some(linked)) {
            state.operator_disconnect = None;
        }
        if !matches!(next, Phase::Linked(_)) {
            state.failed_operator_disconnect = None;
        }
        state.phase = next;
        drop(state);
        self.changed.notify_one();
    }

    /// Prevents a failed connect attempt from later binding to a zombie `Connected` callback.
    pub(crate) fn mark_connect_failed(&self, connect: CommandId) {
        if connect != self.connect_command_id {
            return;
        }
        let mut state = self.lock();
        if matches!(state.phase, Phase::Connecting) {
            state.phase = Phase::ConnectFailed;
            state.operator_disconnect = None;
            state.failed_operator_disconnect = None;
        }
    }

    /// Records that the operator has an admitted disconnect in flight for `connection`.
    pub(crate) fn expect_operator_disconnect(&self, connect: CommandId, connection: ConnectionId) {
        if connect != self.connect_command_id {
            return;
        }
        let mut state = self.lock();
        match state.phase {
            Phase::Ended(_) | Phase::Closed | Phase::ConnectFailed => return,
            Phase::Linked(linked) if linked != connection => return,
            Phase::Connecting | Phase::Linked(_) => {}
        }
        state.operator_disconnect = Some(connection);
    }

    /// Clears a previously recorded operator disconnect when that command was rejected or failed
    /// without ending the link, so a later passive loss is still reported as `Unrequested`.
    /// When an accepted disconnect failed with `Some(command_id)`, retain that command identity so
    /// a delayed `ConnectionStateChanged(Some(command_id), Err)` still resolves as `Requested`.
    pub(crate) fn clear_operator_disconnect(
        &self,
        connect: CommandId,
        connection: ConnectionId,
        failed_command: Option<CommandId>,
    ) {
        if connect != self.connect_command_id {
            return;
        }
        let mut state = self.lock();
        if state.operator_disconnect == Some(connection) {
            state.operator_disconnect = None;
        }
        if let Some(command_id) = failed_command
            && match state.phase {
                Phase::Connecting => true,
                Phase::Linked(linked) => linked == connection,
                Phase::Ended(_) | Phase::Closed | Phase::ConnectFailed => false,
            }
        {
            state.failed_operator_disconnect = Some((connection, command_id));
        }
    }

    /// The owner retired: this capability cannot observe anything further.
    pub(crate) fn close(&self) {
        let mut state = self.lock();
        if matches!(state.phase, Phase::Ended(_) | Phase::Closed) {
            return;
        }
        state.phase = Phase::Ended(ConnectionEnd {
            reason: ConnectionEndReason::OwnerClosed,
            error: None,
        });
        drop(state);
        self.changed.notify_one();
    }

    pub(crate) fn fail_unavailable(&self) {
        let mut state = self.lock();
        if matches!(state.phase, Phase::Ended(_) | Phase::Closed) {
            return;
        }
        state.phase = Phase::Closed;
        drop(state);
        self.changed.notify_one();
    }

    /// Cancel-safe pending pull. Dropping this future never ends or retires the link.
    pub async fn next_end(&self) -> Result<ConnectionEnd, RetainedLaneError> {
        let Some(_pull) = PullGuard::acquire(&self.pulling) else {
            return Err(RetainedLaneError::Pending);
        };
        loop {
            let changed = self.changed.notified();
            {
                let state = self.lock();
                match &state.phase {
                    Phase::Ended(end) => return Ok(end.clone()),
                    Phase::Closed => return Err(RetainedLaneError::Unavailable),
                    Phase::Connecting | Phase::ConnectFailed | Phase::Linked(_) => {}
                }
            }
            changed.await;
        }
    }
}

fn transition(
    phase: &Phase,
    is_own_connect: bool,
    connection_id: ConnectionId,
    result: &ConnectionStateResult,
    operator_disconnect_expected: bool,
) -> Option<Phase> {
    let reason = if operator_disconnect_expected {
        ConnectionEndReason::Requested
    } else {
        ConnectionEndReason::Unrequested
    };
    match phase {
        Phase::Ended(_) | Phase::Closed | Phase::ConnectFailed => None,
        Phase::Connecting => match result {
            ConnectionStateResult::Ok {
                state: ConnectionState::Connected,
            } if is_own_connect => Some(Phase::Linked(connection_id)),
            _ => None,
        },
        Phase::Linked(linked) => {
            if *linked != connection_id {
                return None;
            }
            match result {
                ConnectionStateResult::Ok {
                    state: ConnectionState::Disconnected,
                } => Some(Phase::Ended(ConnectionEnd {
                    reason,
                    error: None,
                })),
                ConnectionStateResult::Err { error } => Some(Phase::Ended(ConnectionEnd {
                    reason,
                    error: Some(error.clone()),
                })),
                ConnectionStateResult::Ok { .. } => None,
            }
        }
    }
}

#[cfg(test)]
#[path = "connection_tests.rs"]
mod tests;
