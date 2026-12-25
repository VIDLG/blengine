use bleng_core::{
    BleEvent, CommandDispatchError, CommandId, ConnectionId, ConnectionState, ConnectionStateResult,
};

use crate::waiter::{WaiterOutcome, WaiterSuccess};

use super::{
    BufferedEventDisposition, CancellationDecision, CommandProgress, DispatchAction,
    DispatchResolution, is_connection_lost,
};

pub(super) struct DisconnectReservation {
    pub(super) progress: CommandProgress,
    disconnect_evidence: bool,
}

impl DisconnectReservation {
    pub(super) fn new(command_id: CommandId) -> Self {
        Self {
            progress: CommandProgress::new(command_id),
            disconnect_evidence: false,
        }
    }

    delegate::delegate! {
        to self.progress {
            pub(super) fn command_id(&self) -> CommandId;
            pub(super) fn owns_command(&self, command_id: CommandId) -> bool;
        }
    }

    /// Disconnect is not cancellable; completed evidence only changes the reported decision.
    pub(super) fn cancellation_decision(&self) -> CancellationDecision {
        if self.is_complete() {
            CancellationDecision::AlreadyCompleted
        } else {
            CancellationDecision::NotCancellable
        }
    }

    /// Dispatch timing applies only to buffering, not domain evidence recording.
    pub(super) fn should_buffer_event(
        &self,
        event: &BleEvent,
        expected: ConnectionId,
        connect_cmd: CommandId,
        last_failed_disconnect: Option<CommandId>,
    ) -> bool {
        if !self.progress.is_awaiting_dispatch_result() {
            return false;
        }
        let connected_after_buffered_link_end =
            matches!(
                event,
                BleEvent::ConnectionStateChanged {
                    command_id: Some(id),
                    connection_id,
                    result: ConnectionStateResult::Ok {
                        state: ConnectionState::Connected,
                    },
                } if *connection_id == expected && *id == connect_cmd
            ) && self
                .progress
                .has_buffered_link_end(expected, connect_cmd, last_failed_disconnect);
        self.matches_related_event(event, expected, Some(connect_cmd), last_failed_disconnect)
            || super::is_connect_terminal(event, connect_cmd)
            || connected_after_buffered_link_end
    }

    /// Resolves this disconnect's evidence; the parent owns slot removal on rejection.
    pub(super) fn resolve_dispatch(
        &mut self,
        result: &Result<(), CommandDispatchError>,
        connection_id: ConnectionId,
        connect_cmd: CommandId,
        last_failed_disconnect: Option<CommandId>,
    ) -> DispatchResolution {
        if result.is_ok() {
            return self.progress.resolve_accepted_dispatch();
        }
        self.progress
            .resolve_rejected_dispatch(DispatchAction::NoAction, |event| {
                classify_rejected_child_event(
                    event,
                    connection_id,
                    connect_cmd,
                    last_failed_disconnect,
                )
            })
    }

    /// Records correlated disconnect evidence for this explicit operation.
    /// Passive failure, failed pending connect teardown, and command-correlated disconnect all
    /// prove the domain side of completion.
    pub(super) fn record_event(
        &mut self,
        event: &BleEvent,
        expected: ConnectionId,
        connect_cmd: CommandId,
        last_failed_disconnect: Option<CommandId>,
    ) {
        if self.matches_related_event(event, expected, Some(connect_cmd), last_failed_disconnect) {
            self.disconnect_evidence = true;
        }
    }

    pub(super) fn record_link_ended(&mut self) {
        self.disconnect_evidence = true;
    }

    pub(super) fn waiter_result(&self, connection_id: ConnectionId) -> Option<WaiterOutcome> {
        if let Err(error) = self.progress.terminal_result()? {
            return Some(Err(error));
        }
        self.disconnect_evidence
            .then_some(Ok(WaiterSuccess::Disconnected(connection_id)))
    }

    /// A complete disconnect has accepted dispatch, terminal evidence, and
    /// matching native disconnect evidence.
    pub(super) fn is_complete(&self) -> bool {
        !self.progress.is_awaiting_dispatch_result()
            && self.progress.has_terminal()
            && self.disconnect_evidence
    }

    /// Matches related disconnect, terminal, and passive/connect failure events, not success.
    fn matches_related_event(
        &self,
        event: &BleEvent,
        expected: ConnectionId,
        connect_cmd: Option<CommandId>,
        last_failed_disconnect: Option<CommandId>,
    ) -> bool {
        if super::is_failed_disconnect_loss(event, expected, last_failed_disconnect) {
            return true;
        }
        match event {
            BleEvent::ConnectionStateChanged {
                command_id,
                connection_id,
                result:
                    ConnectionStateResult::Ok {
                        state: ConnectionState::Disconnected,
                    },
            } => {
                *connection_id == expected
                    && command_id
                        .is_none_or(|id| connect_cmd == Some(id) || self.progress.owns_command(id))
            }
            BleEvent::ConnectionStateChanged {
                command_id: None,
                connection_id,
                result: ConnectionStateResult::Err { .. },
            } => *connection_id == expected,
            BleEvent::ConnectionStateChanged {
                command_id: Some(id),
                connection_id,
                result: ConnectionStateResult::Err { .. },
            } => {
                *connection_id == expected
                    && (connect_cmd == Some(*id) || self.progress.owns_command(*id))
            }
            BleEvent::CommandCompleted { command_id, .. } => {
                self.progress.owns_command(*command_id)
            }
            _ => false,
        }
    }
}

/// Ordinary child rejection permits independent passive connection loss and session invalidation.
/// Notification values can enter this FIFO only behind an independent invalidation.
/// I/O maps and fixed discovery/disconnect slots share this connection-level policy;
/// subscriptions deliberately retain their broader commanded-loss policy.
pub(super) fn classify_rejected_child_event(
    event: &BleEvent,
    connection_id: ConnectionId,
    connect_cmd: CommandId,
    last_failed_disconnect: Option<CommandId>,
) -> BufferedEventDisposition {
    if (matches!(
        event,
        BleEvent::ConnectionStateChanged {
            command_id: None,
            ..
        }
    ) && is_connection_lost(event, connection_id))
        || super::is_failed_disconnect_loss(event, connection_id, last_failed_disconnect)
        || super::is_connect_loss(event, connection_id, connect_cmd)
        || super::is_connect_terminal(event, connect_cmd)
        || matches!(
            event,
            BleEvent::ConnectionStateChanged {
                command_id: Some(id),
                connection_id: event_connection,
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Connected,
                },
            } if *event_connection == connection_id && *id == connect_cmd
        )
        || matches!(
            event,
            BleEvent::GattInvalidated {
                connection_id: event_connection,
                ..
            } | BleEvent::NotificationReceived {
                connection_id: event_connection,
                ..
            } if *event_connection == connection_id
        )
    {
        BufferedEventDisposition::Replay
    } else {
        BufferedEventDisposition::Conflict
    }
}
