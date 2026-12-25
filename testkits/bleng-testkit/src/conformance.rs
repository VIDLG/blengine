use std::collections::HashMap;

use bleng_core::{
    BleEvent, BleEventError, BondState, CommandId, ConnectionState, ConnectionStateResult,
    NotificationAction, NotificationMode, NotificationModeRequest, NotificationState,
    ScanStopReason, ScanStopResult,
};

use crate::{CommandKind, RecordedCommand};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandEventKind {
    AdapterSnapshotChanged,
    ScanStarted,
    ScanStopped,
    ConnectionStateChanged,
    GattDiscovered,
    CharacteristicRead,
    CharacteristicWritten,
    NotificationStateChanged,
    RssiRead,
    MtuRead,
    PhyRead,
    DevicesListed,
    PlatformPeerAdopted,
    BondStateChanged,
    DescriptorRead,
    DescriptorWritten,
    CommandCompleted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionExpectation {
    SucceededWithDomain,
    SucceededWithoutDomain,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendContractViolation {
    DuplicateCommandId {
        command_id: CommandId,
    },
    UnknownCommandEvent {
        command_id: CommandId,
        event: CommandEventKind,
    },
    CommandEventMismatch {
        command_id: CommandId,
        operation: CommandKind,
        event: CommandEventKind,
    },
    MissingDomainEventAttempt {
        command_id: CommandId,
        operation: CommandKind,
    },
    DuplicateDomainEventAttempt {
        command_id: CommandId,
        operation: CommandKind,
        attempt_count: usize,
    },
    UnexpectedDomainEventAttempt {
        command_id: CommandId,
        operation: CommandKind,
    },
    UnexpectedDomainEventBeforeFailure {
        command_id: CommandId,
        operation: CommandKind,
    },
    FailureEventErrorMismatch {
        command_id: CommandId,
    },
    FailureDomainWithSuccessfulTerminal {
        command_id: CommandId,
    },
    MissingTerminalAttempt {
        command_id: CommandId,
    },
    TerminalOutcomeMismatch {
        command_id: CommandId,
        expected: CompletionExpectation,
    },
    EventEmissionBeforeDispatchRejection {
        operation: CommandKind,
        emitted_event_count: usize,
    },
    EventAfterDispatchRejection {
        command_id: CommandId,
    },
    DuplicateTerminalAttempt {
        command_id: CommandId,
    },
    EventAfterTerminalAttempt {
        command_id: CommandId,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DispatchState {
    Dispatching,
    Accepted,
    Rejected,
}

struct TrackedCommand {
    command: RecordedCommand,
    dispatch_state: DispatchState,
    event_attempt_count: usize,
    domain_event_attempt_count: usize,
    domain_error: Option<BleEventError>,
    terminal_attempted: bool,
    terminal_error: Option<BleEventError>,
}

#[derive(Default)]
pub struct BackendConformanceTracker {
    commands: HashMap<CommandId, TrackedCommand>,
    violations: Vec<BackendContractViolation>,
}

impl BackendConformanceTracker {
    pub fn begin_dispatch(&mut self, command: RecordedCommand) {
        let command_id = command.command_id();
        if self.commands.contains_key(&command_id) {
            self.violations
                .push(BackendContractViolation::DuplicateCommandId { command_id });
            return;
        }
        self.commands.insert(
            command_id,
            TrackedCommand {
                command,
                dispatch_state: DispatchState::Dispatching,
                event_attempt_count: 0,
                domain_event_attempt_count: 0,
                domain_error: None,
                terminal_attempted: false,
                terminal_error: None,
            },
        );
    }

    pub fn finish_dispatch(&mut self, command_id: CommandId, accepted: bool) {
        let Some(command) = self.commands.get_mut(&command_id) else {
            return;
        };
        command.dispatch_state = if accepted {
            DispatchState::Accepted
        } else {
            DispatchState::Rejected
        };
        if !accepted && command.event_attempt_count != 0 {
            self.violations.push(
                BackendContractViolation::EventEmissionBeforeDispatchRejection {
                    operation: CommandKind::of(&command.command),
                    emitted_event_count: command.event_attempt_count,
                },
            );
        }
    }

    pub fn record_event_attempt(&mut self, event: &BleEvent) {
        let Some((command_id, event_kind)) = command_event(event) else {
            return;
        };
        let Some(command) = self.commands.get_mut(&command_id) else {
            self.violations
                .push(BackendContractViolation::UnknownCommandEvent {
                    command_id,
                    event: event_kind,
                });
            return;
        };

        command.event_attempt_count += 1;
        let operation = CommandKind::of(&command.command);
        let mut violations = Vec::new();
        if command.dispatch_state == DispatchState::Rejected {
            violations.push(BackendContractViolation::EventAfterDispatchRejection { command_id });
        }
        if event_kind == CommandEventKind::CommandCompleted {
            if command.terminal_attempted {
                violations.push(BackendContractViolation::DuplicateTerminalAttempt { command_id });
            } else {
                command.terminal_attempted = true;
                let BleEvent::CommandCompleted { error, .. } = event else {
                    unreachable!();
                };
                command.terminal_error = error.clone();
            }
        } else {
            if command.terminal_attempted {
                violations.push(BackendContractViolation::EventAfterTerminalAttempt { command_id });
            }
            if command_matches_event(&command.command, event) {
                if !command_event_is_progress(&command.command, event) {
                    command.domain_event_attempt_count += 1;
                    command.domain_error = command_domain_error(event).cloned();
                }
            } else {
                violations.push(BackendContractViolation::CommandEventMismatch {
                    command_id,
                    operation,
                    event: event_kind,
                });
            }
        }
        self.violations.extend(violations);
    }

    pub fn finish_completion(&mut self, command_id: CommandId, expected: CompletionExpectation) {
        let Some(command) = self.commands.get(&command_id) else {
            return;
        };
        let operation = CommandKind::of(&command.command);
        match expected {
            CompletionExpectation::SucceededWithDomain => {
                match command.domain_event_attempt_count {
                    0 => {
                        self.violations
                            .push(BackendContractViolation::MissingDomainEventAttempt {
                                command_id,
                                operation,
                            })
                    }
                    1 => {}
                    attempt_count => self.violations.push(
                        BackendContractViolation::DuplicateDomainEventAttempt {
                            command_id,
                            operation,
                            attempt_count,
                        },
                    ),
                }
                if command.domain_error.is_some() {
                    self.violations.push(
                        BackendContractViolation::FailureDomainWithSuccessfulTerminal {
                            command_id,
                        },
                    );
                }
            }
            CompletionExpectation::SucceededWithoutDomain => {
                if command.domain_event_attempt_count != 0 {
                    self.violations
                        .push(BackendContractViolation::UnexpectedDomainEventAttempt {
                            command_id,
                            operation,
                        });
                }
            }
            CompletionExpectation::Failed => {
                if command.domain_event_attempt_count > 1 {
                    self.violations
                        .push(BackendContractViolation::DuplicateDomainEventAttempt {
                            command_id,
                            operation,
                            attempt_count: command.domain_event_attempt_count,
                        });
                }
                if command.domain_event_attempt_count == 1 {
                    match &command.domain_error {
                        Some(error) if command.terminal_error.as_ref() != Some(error) => {
                            self.violations.push(
                                BackendContractViolation::FailureEventErrorMismatch { command_id },
                            )
                        }
                        None => self.violations.push(
                            BackendContractViolation::UnexpectedDomainEventBeforeFailure {
                                command_id,
                                operation,
                            },
                        ),
                        Some(_) => {}
                    }
                }
            }
        }
        if !command.terminal_attempted {
            self.violations
                .push(BackendContractViolation::MissingTerminalAttempt { command_id });
            return;
        }
        let terminal_failed = command.terminal_error.is_some();
        let outcome_matches = match expected {
            CompletionExpectation::SucceededWithDomain
            | CompletionExpectation::SucceededWithoutDomain => !terminal_failed,
            CompletionExpectation::Failed => terminal_failed,
        };
        if !outcome_matches {
            self.violations
                .push(BackendContractViolation::TerminalOutcomeMismatch {
                    command_id,
                    expected,
                });
        }
    }

    pub fn terminal_attempted(&self, command_id: CommandId) -> bool {
        self.commands
            .get(&command_id)
            .is_some_and(|command| command.terminal_attempted)
    }

    pub fn violations(&self) -> &[BackendContractViolation] {
        &self.violations
    }
}

pub(crate) fn command_event(event: &BleEvent) -> Option<(CommandId, CommandEventKind)> {
    match event {
        BleEvent::AdapterSnapshotChanged {
            command_id: Some(command_id),
            ..
        } => Some((*command_id, CommandEventKind::AdapterSnapshotChanged)),
        BleEvent::ScanStarted { command_id, .. } => {
            Some((*command_id, CommandEventKind::ScanStarted))
        }
        BleEvent::ScanStopped {
            result:
                ScanStopResult::Ok {
                    reason: ScanStopReason::Requested { command_id },
                },
            ..
        } => Some((*command_id, CommandEventKind::ScanStopped)),
        BleEvent::ConnectionStateChanged {
            command_id: Some(command_id),
            ..
        } => Some((*command_id, CommandEventKind::ConnectionStateChanged)),
        BleEvent::GattDiscovered { command_id, .. } => {
            Some((*command_id, CommandEventKind::GattDiscovered))
        }
        BleEvent::CharacteristicRead { command_id, .. } => {
            Some((*command_id, CommandEventKind::CharacteristicRead))
        }
        BleEvent::CharacteristicWritten { command_id, .. } => {
            Some((*command_id, CommandEventKind::CharacteristicWritten))
        }
        BleEvent::DescriptorRead { command_id, .. } => {
            Some((*command_id, CommandEventKind::DescriptorRead))
        }
        BleEvent::DescriptorWritten { command_id, .. } => {
            Some((*command_id, CommandEventKind::DescriptorWritten))
        }
        BleEvent::NotificationStateChanged { command_id, .. } => {
            Some((*command_id, CommandEventKind::NotificationStateChanged))
        }
        BleEvent::RssiRead { command_id, .. } => Some((*command_id, CommandEventKind::RssiRead)),
        BleEvent::MtuRead { command_id, .. } => Some((*command_id, CommandEventKind::MtuRead)),
        BleEvent::PhyRead { command_id, .. } => Some((*command_id, CommandEventKind::PhyRead)),
        BleEvent::DevicesListed { command_id, .. } => {
            Some((*command_id, CommandEventKind::DevicesListed))
        }
        BleEvent::PlatformPeerAdopted { command_id, .. } => {
            Some((*command_id, CommandEventKind::PlatformPeerAdopted))
        }
        BleEvent::BondStateChanged {
            command_id: Some(command_id),
            ..
        } => Some((*command_id, CommandEventKind::BondStateChanged)),
        BleEvent::CommandCompleted { command_id, .. } => {
            Some((*command_id, CommandEventKind::CommandCompleted))
        }
        BleEvent::AdapterSnapshotChanged {
            command_id: None, ..
        }
        | BleEvent::AdvertisementObserved { .. }
        | BleEvent::ScanStopped { .. }
        | BleEvent::ConnectionStateChanged {
            command_id: None, ..
        }
        | BleEvent::BondStateChanged {
            command_id: None, ..
        }
        | BleEvent::NotificationReceived { .. }
        | BleEvent::GattInvalidated { .. }
        | BleEvent::CompanionPresenceChanged { .. }
        | BleEvent::BackendError { .. } => None,
    }
}

fn command_domain_error(event: &BleEvent) -> Option<&BleEventError> {
    match event {
        BleEvent::ConnectionStateChanged {
            result: ConnectionStateResult::Err { error },
            ..
        } => Some(error),
        _ => None,
    }
}

fn command_event_is_progress(command: &RecordedCommand, event: &BleEvent) -> bool {
    matches!(
        (command, event),
        (
            RecordedCommand::Connect(_),
            BleEvent::ConnectionStateChanged {
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Connecting
                },
                ..
            },
        ) | (
            RecordedCommand::Disconnect(_),
            BleEvent::ConnectionStateChanged {
                result: ConnectionStateResult::Ok {
                    state: ConnectionState::Disconnecting
                },
                ..
            },
        ) | (
            RecordedCommand::CreateBond(_),
            BleEvent::BondStateChanged {
                state: BondState::Bonding | BondState::None,
                ..
            },
        ) | (
            RecordedCommand::RemoveBond(_),
            BleEvent::BondStateChanged {
                state: BondState::Bonding | BondState::Bonded,
                ..
            },
        )
    )
}

pub(crate) fn command_matches_event(command: &RecordedCommand, event: &BleEvent) -> bool {
    match (command, event) {
        (
            RecordedCommand::Initialize(command),
            BleEvent::AdapterSnapshotChanged {
                command_id: Some(command_id),
                ..
            },
        ) => command.command_id == *command_id,
        (
            RecordedCommand::StartScan(command),
            BleEvent::ScanStarted {
                command_id,
                scan_id,
            },
        ) => command.command_id == *command_id && command.scan_session_id == *scan_id,
        (
            RecordedCommand::StopScan(command),
            BleEvent::ScanStopped {
                scan_id,
                result:
                    ScanStopResult::Ok {
                        reason: ScanStopReason::Requested { command_id },
                    },
            },
        ) => command.command_id == *command_id && command.scan_session_id == *scan_id,
        (
            RecordedCommand::Connect(command),
            BleEvent::ConnectionStateChanged {
                command_id: Some(command_id),
                connection_id,
                result,
            },
        ) => {
            command.command_id == *command_id
                && command.connection_id == *connection_id
                && matches!(
                    result,
                    ConnectionStateResult::Ok {
                        state: ConnectionState::Connecting | ConnectionState::Connected,
                    } | ConnectionStateResult::Err { .. }
                )
        }
        (
            RecordedCommand::Disconnect(command),
            BleEvent::ConnectionStateChanged {
                command_id: Some(command_id),
                connection_id,
                result,
            },
        ) => {
            command.command_id == *command_id
                && command.connection_id == *connection_id
                && matches!(
                    result,
                    ConnectionStateResult::Ok {
                        state: ConnectionState::Disconnecting | ConnectionState::Disconnected,
                    } | ConnectionStateResult::Err { .. }
                )
        }
        (
            RecordedCommand::DiscoverGatt(command),
            BleEvent::GattDiscovered {
                command_id,
                database,
            },
        ) => {
            command.command_id == *command_id
                && command.connection_id == database.connection_id
                && command.gatt_session_id == database.gatt_session_id
        }
        (
            RecordedCommand::ReadCharacteristic(command),
            BleEvent::CharacteristicRead {
                command_id,
                connection_id,
                gatt_session_id,
                characteristic_id,
                ..
            },
        ) => {
            command.command_id == *command_id
                && command.connection_id == *connection_id
                && command.gatt_session_id == *gatt_session_id
                && command.characteristic_id == *characteristic_id
        }
        (
            RecordedCommand::WriteCharacteristic(command),
            BleEvent::CharacteristicWritten {
                command_id,
                connection_id,
                gatt_session_id,
                characteristic_id,
            },
        ) => {
            command.command_id == *command_id
                && command.connection_id == *connection_id
                && command.gatt_session_id == *gatt_session_id
                && command.characteristic_id == *characteristic_id
        }
        (
            RecordedCommand::ReadDescriptor(command),
            BleEvent::DescriptorRead {
                command_id,
                connection_id,
                gatt_session_id,
                characteristic_id,
                descriptor_id,
                ..
            },
        ) => {
            command.command_id == *command_id
                && command.connection_id == *connection_id
                && command.gatt_session_id == *gatt_session_id
                && command.characteristic_id == *characteristic_id
                && command.descriptor_id == *descriptor_id
        }
        (
            RecordedCommand::WriteDescriptor(command),
            BleEvent::DescriptorWritten {
                command_id,
                connection_id,
                gatt_session_id,
                characteristic_id,
                descriptor_id,
            },
        ) => {
            command.command_id == *command_id
                && command.connection_id == *connection_id
                && command.gatt_session_id == *gatt_session_id
                && command.characteristic_id == *characteristic_id
                && command.descriptor_id == *descriptor_id
        }
        (
            RecordedCommand::SetNotifications(command),
            BleEvent::NotificationStateChanged {
                command_id,
                connection_id,
                gatt_session_id,
                subscription_id,
                characteristic_id,
                state,
            },
        ) => {
            let action_matches = matches!(
                (command.action, state),
                (
                    NotificationAction::Enable {
                        mode: NotificationModeRequest::PlatformDefault,
                    },
                    NotificationState::Enabled { .. },
                ) | (
                    NotificationAction::Enable {
                        mode: NotificationModeRequest::RequireNotification,
                    },
                    NotificationState::Enabled {
                        actual_mode: Some(NotificationMode::Notification),
                    },
                ) | (
                    NotificationAction::Enable {
                        mode: NotificationModeRequest::RequireIndication,
                    },
                    NotificationState::Enabled {
                        actual_mode: Some(NotificationMode::Indication),
                    },
                ) | (NotificationAction::Disable, NotificationState::Disabled)
            );
            command.command_id == *command_id
                && command.connection_id == *connection_id
                && command.gatt_session_id == *gatt_session_id
                && command.subscription_id == *subscription_id
                && command.characteristic_id == *characteristic_id
                && action_matches
        }
        (
            RecordedCommand::ReadRssi(command),
            BleEvent::RssiRead {
                command_id,
                connection_id,
                ..
            },
        ) => command.command_id == *command_id && command.connection_id == *connection_id,
        (
            RecordedCommand::Mtu(command),
            BleEvent::MtuRead {
                command_id,
                connection_id,
                ..
            },
        ) => command.command_id == *command_id && command.connection_id == *connection_id,
        (
            RecordedCommand::Phy(command),
            BleEvent::PhyRead {
                command_id,
                connection_id,
                ..
            },
        ) => command.command_id == *command_id && command.connection_id == *connection_id,
        (
            RecordedCommand::CreateBond(command),
            BleEvent::BondStateChanged {
                command_id: Some(command_id),
                connection_id,
                state,
            },
        ) => {
            command.command_id == *command_id
                && command.connection_id == *connection_id
                && matches!(
                    state,
                    BondState::Bonding | BondState::Bonded | BondState::None
                )
        }
        (
            RecordedCommand::RemoveBond(command),
            BleEvent::BondStateChanged {
                command_id: Some(command_id),
                connection_id,
                state,
            },
        ) => {
            command.command_id == *command_id
                && command.connection_id == *connection_id
                && matches!(
                    state,
                    BondState::Bonding | BondState::Bonded | BondState::None
                )
        }
        (RecordedCommand::QueryDevices(command), BleEvent::DevicesListed { command_id, .. }) => {
            command.command_id == *command_id
        }
        (
            RecordedCommand::AdoptPlatform(command),
            BleEvent::PlatformPeerAdopted { command_id, .. },
        ) => command.command_id == *command_id,
        (_, BleEvent::CommandCompleted { command_id, .. }) => command.command_id() == *command_id,
        _ => false,
    }
}

#[cfg(test)]
#[path = "conformance_tests.rs"]
mod tests;
