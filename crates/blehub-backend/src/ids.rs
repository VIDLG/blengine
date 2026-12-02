//! The monotonic allocator both backends use for ids that must never come back.
//!
//! An attribute id names one discovered service, characteristic or descriptor for as long as the
//! backend lives. If a retired id could be handed out again, a command built against an old topology
//! would silently address a different attribute — the exact failure the "ids are never reused" rule
//! exists to prevent. Only the rule lives here; which kind of id a backend allocates, and how many
//! counters it keeps, stays with the platform (Apple keeps one attribute counter, Android one per
//! kind).

/// One never-reusing counter.
#[derive(Debug, Default)]
pub struct Monotonic {
    next: u64,
}

impl Monotonic {
    pub const fn new() -> Self {
        Self { next: 0 }
    }

    /// Allocates the next id, or `None` once the space is exhausted.
    ///
    /// Exhaustion refuses rather than reuses: `u64::MAX` is never handed out, so a successful
    /// allocation can always be trusted to be new.
    pub fn allocate(&mut self) -> Option<u64> {
        let value = self.next;
        self.next = self.next.checked_add(1)?;
        Some(value)
    }
}

#[cfg(test)]
#[path = "ids_tests.rs"]
mod tests;
