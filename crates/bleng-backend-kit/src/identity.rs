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

use std::collections::{HashMap, VecDeque};

/// Default upper bound on unpinned peer identities retained in one owner's index.
pub const DEFAULT_MAX_ENTRIES: usize = 4096;

/// A two-way, never-reusing index of peers, keyed by the platform's own identity.
#[derive(Debug)]
pub struct IdentityIndex {
    by_identity: HashMap<String, u64>,
    by_id: HashMap<u64, String>,
    insertion_order: VecDeque<u64>,
    pinned: HashMap<u64, usize>,
    max_entries: usize,
    next: u64,
}

impl Default for IdentityIndex {
    fn default() -> Self {
        Self {
            by_identity: HashMap::new(),
            by_id: HashMap::new(),
            insertion_order: VecDeque::new(),
            pinned: HashMap::new(),
            max_entries: DEFAULT_MAX_ENTRIES,
            next: 0,
        }
    }
}

impl IdentityIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_entries(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            ..Self::default()
        }
    }

    /// Pins an allocated id so bounded scan-cache eviction cannot remove it (e.g., an active link).
    pub fn pin(&mut self, id: u64) {
        if self.by_id.contains_key(&id) {
            *self.pinned.entry(id).or_insert(0) += 1;
        }
    }

    /// Decrements the pin count for `id`, allowing future eviction once unpinned.
    pub fn unpin(&mut self, id: u64) {
        if let Some(count) = self.pinned.get_mut(&id) {
            if *count <= 1 {
                self.pinned.remove(&id);
            } else {
                *count -= 1;
            }
        }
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
        self.allocate_with_eviction(identity).map(|(id, _)| id)
    }

    /// Allocates an id for `identity` and returns any evicted `(id, identity)` pairs so callers
    /// holding parallel native-handle maps can drop evicted entries without leaking.
    pub fn allocate_with_eviction(&mut self, identity: &str) -> Option<(u64, Vec<(u64, String)>)> {
        if let Some(id) = self.by_identity.get(identity) {
            return Some((*id, Vec::new()));
        }
        let id = self.next;
        self.next = self.next.checked_add(1)?;
        let evicted = self.evict_if_full();
        self.by_identity.insert(identity.to_owned(), id);
        self.by_id.insert(id, identity.to_owned());
        self.insertion_order.push_back(id);
        Some((id, evicted))
    }

    fn evict_if_full(&mut self) -> Vec<(u64, String)> {
        let mut evicted = Vec::new();
        while self.by_id.len() >= self.max_entries {
            let Some(pos) = self
                .insertion_order
                .iter()
                .position(|id| !self.pinned.contains_key(id))
            else {
                break;
            };
            let Some(evict_id) = self.insertion_order.remove(pos) else {
                break;
            };
            if let Some(identity) = self.by_id.remove(&evict_id) {
                self.by_identity.remove(&identity);
                evicted.push((evict_id, identity));
            }
        }
        evicted
    }

    /// Forgets every identity, for owner retirement.
    ///
    /// The counter deliberately keeps going: clearing the index must not make an id available again.
    pub fn clear(&mut self) {
        self.by_identity.clear();
        self.by_id.clear();
        self.insertion_order.clear();
        self.pinned.clear();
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
