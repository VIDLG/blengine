//! Per-link serialized GATT operation lane.
//!
//! Both CoreBluetooth and Android BLE execute one link-scoped GATT operation at a time and queue
//! subsequent requests in FIFO order. This module captures the platform-agnostic state machine:
//! active slot, FIFO queue, queued-only cancellation, and fail-closed retirement.

use std::collections::VecDeque;
use std::time::Duration;

use bleng_core::{
    BleErrorCategory, BleEvent, BleEventError, CancelOutcome, CommandDispatchError, CommandId,
};

use crate::timer::{TimerHandle, WatchdogSlot};
use crate::{command_completed, event_error};

/// Minimal identity every platform-local operation record exposes to the lane.
pub trait QueuedOperation {
    fn command_id(&self) -> CommandId;
}

/// One link's serialized in-flight slot plus FIFO queue of pending operations.
#[derive(Debug)]
pub struct OperationLane<Op> {
    active: Option<Op>,
    queue: VecDeque<Op>,
}

impl<Op> Default for OperationLane<Op> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Op> OperationLane<Op> {
    pub fn new() -> Self {
        Self {
            active: None,
            queue: VecDeque::new(),
        }
    }

    /// True when neither an active operation nor queued work is pending.
    pub fn is_free(&self) -> bool {
        self.active.is_none() && self.queue.is_empty()
    }

    /// True when at least one operation is active or queued.
    pub fn has_pending(&self) -> bool {
        !self.is_free()
    }

    /// Number of operations currently tracked (active + queued).
    pub fn len(&self) -> usize {
        usize::from(self.active.is_some()) + self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.is_free()
    }

    /// All accepted work in dispatch order, including the active native call.
    pub fn pending(&self) -> impl Iterator<Item = &Op> {
        self.active.iter().chain(&self.queue)
    }

    pub fn active(&self) -> Option<&Op> {
        self.active.as_ref()
    }

    pub fn active_mut(&mut self) -> Option<&mut Op> {
        self.active.as_mut()
    }

    pub fn take_active(&mut self) -> Option<Op> {
        self.active.take()
    }

    pub fn set_active(&mut self, operation: Op) {
        debug_assert!(self.active.is_none());
        self.active = Some(operation);
    }

    pub fn front(&self) -> Option<&Op> {
        self.queue.front()
    }

    /// Restore the head just removed by `pop_front` when the platform has no write capacity.
    pub fn requeue_front(&mut self, operation: Op) {
        debug_assert!(self.len() < bleng_core::MAX_PENDING_IO_PER_CONNECTION);
        self.queue.push_front(operation);
    }

    /// Admit new work against the same active-plus-queued budget as Bleng's reservations.
    pub fn try_push_back(&mut self, operation: Op) -> Result<(), CommandDispatchError> {
        if self.len() >= bleng_core::MAX_PENDING_IO_PER_CONNECTION {
            return Err(CommandDispatchError::ResourceExhausted {
                detail: "the connection's native I/O queue is full".to_owned(),
            });
        }
        self.queue.push_back(operation);
        Ok(())
    }

    pub fn pop_front(&mut self) -> Option<Op> {
        self.queue.pop_front()
    }
}

impl<Op: QueuedOperation> OperationLane<Op> {
    /// Retires the active operation (with `active_error`) and every queued operation (with
    /// `queued_error`), pushing one `CommandCompleted` per retired command.
    pub fn retire(
        &mut self,
        active_error: BleEventError,
        queued_error: BleEventError,
        events: &mut Vec<BleEvent>,
    ) {
        if let Some(active) = self.active.take() {
            events.push(command_completed(active.command_id(), Some(active_error)));
        }
        while let Some(queued) = self.queue.pop_front() {
            events.push(command_completed(
                queued.command_id(),
                Some(queued_error.clone()),
            ));
        }
    }

    /// Retires any active or queued operations matching `predicate` with `error`, preserving the
    /// relative order of retained queued operations. Returns the retired active operation (if any)
    /// so the caller can disarm its watchdog or mark it retiring.
    pub fn retire_where(
        &mut self,
        mut predicate: impl FnMut(&Op) -> bool,
        error: &BleEventError,
        events: &mut Vec<BleEvent>,
    ) -> Option<Op> {
        let retired_active = if self.active.as_ref().is_some_and(&mut predicate) {
            let active = self.active.take();
            if let Some(op) = active.as_ref() {
                events.push(command_completed(op.command_id(), Some(error.clone())));
            }
            active
        } else {
            None
        };
        let mut kept = VecDeque::with_capacity(self.queue.len());
        while let Some(op) = self.queue.pop_front() {
            if predicate(&op) {
                events.push(command_completed(op.command_id(), Some(error.clone())));
            } else {
                kept.push_back(op);
            }
        }
        self.queue = kept;
        retired_active
    }

    /// Withdraws a queued operation locally (emitting a `Cancelled` terminal) or reports
    /// `NotCancellable` if `command_id` is already active at the platform. Returns `None` if this
    /// lane does not own `command_id`.
    pub fn cancel(
        &mut self,
        command_id: CommandId,
        events: &mut Vec<BleEvent>,
    ) -> Option<CancelOutcome> {
        if self
            .active
            .as_ref()
            .is_some_and(|op| op.command_id() == command_id)
        {
            return Some(CancelOutcome::NotCancellable);
        }
        if let Some(position) = self
            .queue
            .iter()
            .position(|op| op.command_id() == command_id)
        {
            let _ = self.queue.remove(position);
            events.push(command_completed(
                command_id,
                Some(event_error(
                    BleErrorCategory::Cancelled,
                    "operation cancelled before dispatch",
                )),
            ));
            return Some(CancelOutcome::Requested);
        }
        None
    }
}

/// Tracks in-flight native I/O and/or discovery operations whose logical GATT session has already
/// been invalidated or retired, keeping their shared drain watchdog armed until **both** native
/// slots have drained.
///
/// Centralizing this pair prevents the two backends from drifting on whether clearing one orphan
/// slot disarms the watchdog while the other slot is still draining.
#[derive(Debug)]
pub struct OrphanFence<Io, Disc> {
    io: Option<Io>,
    discovery: Option<Disc>,
    watchdog: WatchdogSlot<()>,
}

impl<Io, Disc> Default for OrphanFence<Io, Disc> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Io, Disc> OrphanFence<Io, Disc> {
    pub fn new() -> Self {
        Self {
            io: None,
            discovery: None,
            watchdog: WatchdogSlot::new(),
        }
    }

    pub fn has_io(&self) -> bool {
        self.io.is_some()
    }

    pub fn has_discovery(&self) -> bool {
        self.discovery.is_some()
    }

    /// True while either an orphaned I/O or an orphaned discovery callback is still pending.
    pub fn is_busy(&self) -> bool {
        self.io.is_some() || self.discovery.is_some()
    }

    pub fn io(&self) -> Option<&Io> {
        self.io.as_ref()
    }

    pub fn io_mut(&mut self) -> Option<&mut Io> {
        self.io.as_mut()
    }

    pub fn discovery(&self) -> Option<&Disc> {
        self.discovery.as_ref()
    }

    pub fn discovery_mut(&mut self) -> Option<&mut Disc> {
        self.discovery.as_mut()
    }

    /// Number of occupied orphan slots (`0`, `1`, or `2`).
    pub fn pending_count(&self) -> usize {
        usize::from(self.io.is_some()) + usize::from(self.discovery.is_some())
    }

    pub fn watchdog_active(&self) -> Option<u64> {
        self.watchdog.active().map(|(token, ())| token)
    }

    pub fn set_io_unarmed(&mut self, io: Io) {
        self.io = Some(io);
    }

    pub fn set_discovery_unarmed(&mut self, discovery: Disc) {
        self.discovery = Some(discovery);
    }

    pub fn arm_watchdog(
        &mut self,
        timers: Option<&TimerHandle>,
        connection: u64,
        timeout: Duration,
        next_token: &mut u64,
    ) {
        self.watchdog
            .arm(timers, connection, (), timeout, next_token);
    }

    pub fn set_io(
        &mut self,
        io: Io,
        timers: Option<&TimerHandle>,
        connection: u64,
        timeout: Duration,
        next_token: &mut u64,
    ) {
        self.io = Some(io);
        self.watchdog
            .arm(timers, connection, (), timeout, next_token);
    }

    pub fn set_discovery(
        &mut self,
        discovery: Disc,
        timers: Option<&TimerHandle>,
        connection: u64,
        timeout: Duration,
        next_token: &mut u64,
    ) {
        self.discovery = Some(discovery);
        self.watchdog
            .arm(timers, connection, (), timeout, next_token);
    }

    /// Clears the orphaned I/O slot and disarms the watchdog iff no orphaned discovery remains.
    pub fn take_io(&mut self, timers: Option<&TimerHandle>, connection: u64) -> Option<Io> {
        let taken = self.io.take();
        if !self.is_busy() {
            self.watchdog.disarm(timers, connection);
        }
        taken
    }

    /// Clears the orphaned discovery slot and disarms the watchdog iff no orphaned I/O remains.
    pub fn take_discovery(
        &mut self,
        timers: Option<&TimerHandle>,
        connection: u64,
    ) -> Option<Disc> {
        let taken = self.discovery.take();
        if !self.is_busy() {
            self.watchdog.disarm(timers, connection);
        }
        taken
    }

    /// Clears both orphan slots and disarms the watchdog unconditionally.
    pub fn clear_all(
        &mut self,
        timers: Option<&TimerHandle>,
        connection: u64,
    ) -> (Option<Io>, Option<Disc>) {
        self.watchdog.disarm(timers, connection);
        (self.io.take(), self.discovery.take())
    }

    /// Consumes the armed watchdog token when `token` matches.
    pub fn expire_matching(&mut self, token: u64) -> bool {
        self.watchdog.take_if_matching(token).is_some()
    }
}

#[cfg(test)]
#[path = "lane_tests.rs"]
mod tests;
