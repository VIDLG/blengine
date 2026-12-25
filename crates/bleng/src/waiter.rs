//! Actor-owned caller waiters.
//!
//! A waiter is only the caller-facing half of an operation. The actor-owned
//! reservation state is the single source of BLE operation evidence; this
//! registry delivers the final result at most once and fails connection-bound
//! waiters upon passive connection loss.
//!
//! All registry methods are synchronous and must be called by the owning actor.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use bleng_core::{
    AdapterSnapshot, BleEventError, BondState, CommandDispatchError, CommandId, ConnectionId,
    GattCharacteristicId, GattDatabase, GattDescriptorId, GattSessionId, MtuInfo, NotificationMode,
    PeripheralId, PhyInfo, SubscriptionId,
};
use tokio::sync::oneshot;

const MAX_PENDING: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WaiterSuccess {
    Initialized(AdapterSnapshot),
    DevicesListed(Vec<bleng_core::DeviceRecord>),
    PlatformPeerAdopted(PeripheralId),
    ScanStarted(bleng_core::ScanSessionId),
    ScanStopped(bleng_core::ScanSessionId),
    Connected(ConnectionId),
    Disconnected(ConnectionId),
    RssiRead(ConnectionId, i16),
    MtuRead(ConnectionId, MtuInfo),
    PhyRead(ConnectionId, PhyInfo),
    ConnectionPriorityAccepted(ConnectionId),
    GattCacheRefreshed(ConnectionId),
    BondState(ConnectionId, BondState),
    GattDiscovered(GattDatabase),
    CharacteristicRead {
        connection_id: ConnectionId,
        gatt_session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
        value: Vec<u8>,
    },
    CharacteristicWritten(ConnectionId, GattSessionId, GattCharacteristicId),
    DescriptorRead {
        connection_id: ConnectionId,
        gatt_session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
        descriptor_id: GattDescriptorId,
        value: Vec<u8>,
    },
    DescriptorWritten {
        connection_id: ConnectionId,
        gatt_session_id: GattSessionId,
        characteristic_id: GattCharacteristicId,
        descriptor_id: GattDescriptorId,
    },
    NotificationsEnabled {
        connection_id: ConnectionId,
        gatt_session_id: GattSessionId,
        subscription_id: SubscriptionId,
        characteristic_id: GattCharacteristicId,
        actual_mode: Option<NotificationMode>,
    },
    NotificationsDisabled(
        ConnectionId,
        GattSessionId,
        SubscriptionId,
        GattCharacteristicId,
    ),
}

/// Internal operation outcomes at the actor/waiter boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WaiterError {
    Closed,
    Cancelled,
    Timeout,
    TransportFault,
    DispatchRejected(CommandDispatchError),
    Operation(BleEventError),
    InvalidCommandId,
    CapacityExceeded,
    SubmissionQueueFull,
    ScanBusy,
    ScanNotActive,
    PeripheralBusy,
    ConnectionNotActive,
    GattBusy,
    GattNotReady,
    OperationBusy,
    SubscriptionNotActive,
    Disconnected,
    /// The facade has no attached backend gate to which it can dispatch a command.
    BackendNotAssembled,
    /// A typed operation's one-shot result receiver was already consumed.
    OperationResultConsumed,
    /// The attached backend gate exists, but initialization is incomplete.
    NotInitialized,
    IdExhausted,
}

/// One actor-to-caller result; not evidence that native BLE work has retired.
pub(crate) type WaiterOutcome = Result<WaiterSuccess, WaiterError>;

/// The only reasons that can permanently close a `WaiterRegistry`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WaiterCloseReason {
    /// The owner explicitly closed the runtime.
    Closed,
    /// A runtime fault made further operation dispatch or delivery unsafe.
    TransportFault,
}

impl From<WaiterCloseReason> for WaiterError {
    fn from(reason: WaiterCloseReason) -> Self {
        match reason {
            WaiterCloseReason::Closed => Self::Closed,
            WaiterCloseReason::TransportFault => Self::TransportFault,
        }
    }
}

/// Shared access to one sender, never a second delivery channel. Local queued
/// cancellation and actor settlement compete to take it exactly once.
#[derive(Clone)]
pub(crate) struct WaiterSender(Arc<Mutex<SenderState>>);

enum SenderState {
    Pending(oneshot::Sender<WaiterOutcome>),
    Failed,
    Finished,
}

impl WaiterSender {
    pub(crate) fn new() -> (Self, oneshot::Receiver<WaiterOutcome>) {
        let (sender, receiver) = oneshot::channel();
        (
            Self(Arc::new(Mutex::new(SenderState::Pending(sender)))),
            receiver,
        )
    }

    pub(crate) fn send(&self, result: WaiterOutcome) {
        let sender = {
            let mut state = self.0.lock().expect("waiter sender lock");
            if !matches!(*state, SenderState::Pending(_)) {
                return;
            }
            // A cancellation or loss of delivery does not prove that native work failed.
            let outcome = match &result {
                Ok(_)
                | Err(
                    WaiterError::Cancelled
                    | WaiterError::Timeout
                    | WaiterError::Closed
                    | WaiterError::TransportFault,
                ) => SenderState::Finished,
                Err(_) => SenderState::Failed,
            };
            let SenderState::Pending(sender) = std::mem::replace(&mut *state, outcome) else {
                unreachable!()
            };
            sender
        };
        let _ = sender.send(result);
    }

    pub(crate) fn is_closed(&self) -> bool {
        match &*self.0.lock().expect("waiter sender lock") {
            SenderState::Pending(sender) => sender.is_closed(),
            _ => true,
        }
    }

    pub(crate) fn has_definitive_failure(&self) -> bool {
        matches!(
            *self.0.lock().expect("waiter sender lock"),
            SenderState::Failed
        )
    }
}

/// Caller-facing waiter entry. BLE evidence intentionally does not live here;
/// the matching actor reservation remains alive after this entry is retired.
struct WaiterEntry {
    fails_on_disconnect: bool,
    is_teardown: bool,
    result_tx: WaiterSender,
    deferred_result: Option<WaiterOutcome>,
}

/// Registry local to one actor / Bleng instance.
#[derive(Default)]
pub(crate) struct WaiterRegistry {
    pending: HashMap<CommandId, WaiterEntry>,
    closed: Option<WaiterCloseReason>,
}

impl WaiterRegistry {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn register_sender(
        &mut self,
        command_id: CommandId,
        fails_on_disconnect: bool,
        result_tx: WaiterSender,
    ) -> Result<(), WaiterError> {
        self.register_sender_inner(command_id, fails_on_disconnect, false, result_tx)
    }

    pub(crate) fn register_teardown_sender(
        &mut self,
        command_id: CommandId,
        fails_on_disconnect: bool,
        result_tx: WaiterSender,
    ) -> Result<(), WaiterError> {
        self.register_sender_inner(command_id, fails_on_disconnect, true, result_tx)
    }

    fn register_sender_inner(
        &mut self,
        command_id: CommandId,
        fails_on_disconnect: bool,
        is_teardown: bool,
        result_tx: WaiterSender,
    ) -> Result<(), WaiterError> {
        let error = if let Some(reason) = self.closed {
            Some(reason.into())
        } else if command_id.value == 0 || self.pending.contains_key(&command_id) {
            Some(WaiterError::InvalidCommandId)
        } else {
            self.pending.retain(|_, entry| !entry.result_tx.is_closed());
            let ordinary_pending = self
                .pending
                .values()
                .filter(|entry| !entry.is_teardown)
                .count();
            (!is_teardown && ordinary_pending >= MAX_PENDING)
                .then_some(WaiterError::CapacityExceeded)
        };
        if let Some(error) = error {
            return Err(error);
        }
        self.pending.insert(
            command_id,
            WaiterEntry {
                fails_on_disconnect,
                is_teardown,
                result_tx,
                deferred_result: None,
            },
        );
        Ok(())
    }

    pub(crate) fn discard(&mut self, command_id: CommandId) {
        self.pending.remove(&command_id);
    }

    pub(crate) fn contains(&self, command_id: CommandId) -> bool {
        self.pending.contains_key(&command_id)
    }

    pub(crate) fn defer_result(&mut self, command_id: CommandId, result: WaiterOutcome) {
        if let Some(entry) = self.pending.get_mut(&command_id) {
            entry.deferred_result.get_or_insert(result);
        }
    }

    pub(crate) fn try_finish_deferred(&mut self, command_id: CommandId) -> bool {
        let Some(result) = self
            .pending
            .get_mut(&command_id)
            .and_then(|entry| entry.deferred_result.take())
        else {
            return false;
        };
        self.finish(command_id, result);
        true
    }

    pub(crate) fn finish(&mut self, command_id: CommandId, result: WaiterOutcome) {
        if let Some(entry) = self.pending.remove(&command_id) {
            entry.result_tx.send(result);
        }
    }

    pub(crate) fn disconnect_commands(&mut self, command_ids: impl IntoIterator<Item = CommandId>) {
        for command_id in command_ids {
            if self
                .pending
                .get(&command_id)
                .is_some_and(|entry| entry.fails_on_disconnect && entry.deferred_result.is_none())
            {
                self.finish(command_id, Err(WaiterError::Disconnected));
            }
        }
    }

    pub(crate) fn cancel(&mut self, command_id: CommandId) {
        self.finish(command_id, Err(WaiterError::Cancelled));
    }

    pub(crate) fn close(&mut self, reason: WaiterCloseReason) {
        if self.closed.is_some() {
            return;
        }
        self.closed = Some(reason);
        for (_, entry) in self.pending.drain() {
            let result = match reason {
                WaiterCloseReason::Closed => {
                    entry.deferred_result.unwrap_or(Err(WaiterError::Closed))
                }
                WaiterCloseReason::TransportFault => Err(WaiterError::TransportFault),
            };
            entry.result_tx.send(result);
        }
    }
}

#[cfg(test)]
#[path = "tests/waiter_tests.rs"]
mod tests;
