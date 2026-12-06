//! Per-link serialized GATT operation lane.
//!
//! Both CoreBluetooth and Android BLE execute one link-scoped GATT operation at a time and queue
//! subsequent requests in FIFO order. This module captures the platform-agnostic state machine:
//! active slot, FIFO queue, queued-only cancellation, and fail-closed retirement.

use std::collections::VecDeque;

use bleng_core::{BleErrorCategory, BleEvent, BleEventError, CancelOutcome, CommandId};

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

    pub fn push_front(&mut self, operation: Op) {
        self.queue.push_front(operation);
    }

    pub fn push_back(&mut self, operation: Op) {
        self.queue.push_back(operation);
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

#[cfg(test)]
#[path = "lane_tests.rs"]
mod tests;
