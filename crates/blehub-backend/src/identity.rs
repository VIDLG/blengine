//! The identity index every backend keeps: the platform's identity for a peer, and the id this
//! backend handed out for it.
//!
//! Two rules are why this is not three lines inside each backend:
//!
//! * **An id is never reused.** A retired link's id must never come back to life naming a different
//!   peer, or a stale command could address the wrong device.
//! * **Allocation is idempotent.** The same identity always answers the same id for as long as the
//!   index lives, so one advertisement, one inventory row and one adoption all agree about the peer.
//!
//! The identity itself is opaque: a MAC address on Android, a `CBPeripheral` identifier on Apple.
//! This crate never parses it — it only compares it.

use std::collections::HashMap;

/// A two-way, never-reusing index of peers, keyed by the platform's own identity.
#[derive(Debug, Default)]
pub struct IdentityIndex {
    by_identity: HashMap<String, u64>,
    by_id: HashMap<u64, String>,
    next: u64,
}

impl IdentityIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// The id already handed out for this identity, without allocating one.
    pub fn id_for(&self, identity: &str) -> Option<u64> {
        self.by_identity.get(identity).copied()
    }

    /// The identity behind an id this index handed out.
    pub fn identity_of(&self, id: u64) -> Option<&str> {
        self.by_id.get(&id).map(String::as_str)
    }

    /// The id for this identity, allocating one on first sight.
    ///
    /// `None` means the id space is exhausted. No id is ever reused to cover for it: a wrong peer is
    /// worse than a refusal.
    pub fn allocate(&mut self, identity: &str) -> Option<u64> {
        if let Some(id) = self.by_identity.get(identity) {
            return Some(*id);
        }
        let id = self.next;
        self.next = self.next.checked_add(1)?;
        self.by_identity.insert(identity.to_owned(), id);
        self.by_id.insert(id, identity.to_owned());
        Some(id)
    }

    /// Forgets every identity, for owner retirement.
    ///
    /// The counter deliberately keeps going: clearing the index must not make an id available again.
    pub fn clear(&mut self) {
        self.by_identity.clear();
        self.by_id.clear();
    }

    pub fn len(&self) -> usize {
        self.by_identity.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_identity.is_empty()
    }
}

#[cfg(test)]
#[path = "identity_tests.rs"]
mod tests;
