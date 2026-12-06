//! Bounded, single-pending-pull stream delivery for owner-level event feeds.
//!
//! Both adapter snapshot updates and companion presence transitions follow the exact same
//! bounded-FIFO observation contract: single pending pull enforced structurally via [`PullGuard`],
//! fail-closed overflow at [`MAX_PENDING_STREAM_ITEMS`], fail-closed mutex poisoning, and
//! retained terminal state.

use std::{
    collections::VecDeque,
    sync::{Mutex, MutexGuard, atomic::AtomicBool},
};

use bleng_core::{AdapterSnapshot, CompanionPresence};
use tokio::sync::Notify;

use super::pull_guard::PullGuard;

/// How many unread events one bounded stream lane may hold.
pub const MAX_PENDING_STREAM_ITEMS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StreamDeliveryError {
    #[error("another observation pull is pending")]
    PullBusy,
    #[error("observation stream budget exhausted")]
    Overflow,
    #[error("observation source owner retired")]
    OwnerRetired,
    #[error("observation endpoint detached")]
    Detached,
    #[error("observation synchronization failed")]
    Unavailable,
}

pub type AdapterDelivery = BoundedStreamLane<AdapterSnapshot>;
pub type CompanionPresenceDelivery = BoundedStreamLane<CompanionPresence>;

#[derive(Debug)]
struct StreamState<T> {
    items: VecDeque<T>,
    /// Retained: reading it twice returns it twice. Only the first failure is kept, so a later
    /// close can never conceal an earlier one.
    terminal: Option<StreamDeliveryError>,
}

impl<T> Default for StreamState<T> {
    fn default() -> Self {
        Self {
            items: VecDeque::new(),
            terminal: None,
        }
    }
}

impl<T> StreamState<T> {
    fn fail(&mut self, error: StreamDeliveryError) {
        self.items.clear();
        if self.terminal.is_none() {
            self.terminal = Some(error);
        }
    }
}

/// One owner-bound, single-pending-pull observation endpoint for a typed event stream.
pub struct BoundedStreamLane<T> {
    state: Mutex<StreamState<T>>,
    changed: Notify,
    pulling: AtomicBool,
}

impl<T: std::fmt::Debug> std::fmt::Debug for BoundedStreamLane<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoundedStreamLane")
            .field("state", &self.state)
            .field("pulling", &self.pulling)
            .finish_non_exhaustive()
    }
}

impl<T> Default for BoundedStreamLane<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> BoundedStreamLane<T> {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(StreamState::default()),
            changed: Notify::new(),
            pulling: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, StreamState<T>> {
        self.state.lock().unwrap_or_else(|poisoned| {
            let mut state = poisoned.into_inner();
            state.fail(StreamDeliveryError::Unavailable);
            self.changed.notify_one();
            state
        })
    }

    pub(crate) fn offer(&self, item: T) {
        let mut state = self.lock();
        if state.terminal.is_some() {
            return;
        }
        if state.items.len() == MAX_PENDING_STREAM_ITEMS {
            state.fail(StreamDeliveryError::Overflow);
        } else {
            state.items.push_back(item);
        }
        drop(state);
        self.changed.notify_one();
    }

    /// Cancel-safe pending pull: dropping the future retires this pull only.
    pub async fn next_event(&self) -> Result<T, StreamDeliveryError> {
        let Some(_pull) = PullGuard::acquire(&self.pulling) else {
            return Err(StreamDeliveryError::PullBusy);
        };
        loop {
            let changed = self.changed.notified();
            {
                let mut state = self.lock();
                if let Some(item) = state.items.pop_front() {
                    return Ok(item);
                }
                if let Some(error) = state.terminal {
                    return Err(error);
                }
            }
            changed.await;
        }
    }

    pub(crate) fn fail_unavailable(&self) {
        self.lock().fail(StreamDeliveryError::Unavailable);
        self.changed.notify_one();
    }

    pub(crate) fn close(&self) {
        self.lock().fail(StreamDeliveryError::OwnerRetired);
        self.changed.notify_one();
    }

    /// Ends observation only. The adapter, association, and every operation stay untouched.
    pub fn detach(&self) {
        self.lock().fail(StreamDeliveryError::Detached);
        self.changed.notify_one();
    }
}

#[cfg(test)]
#[path = "stream_tests.rs"]
mod tests;
