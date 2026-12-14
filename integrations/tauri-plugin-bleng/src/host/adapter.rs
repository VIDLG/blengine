use super::*;

/// The newest adapter snapshot this window observed, with the version a pull passes back.
///
/// The adapter is a **state**, not a stream: latest-wins plus a monotonic version is all a window
/// needs to never miss a change, and it needs no private queue — a backlog would be exactly the
/// unbounded buffer the whole model avoids. Every write wakes parked pulls; retirement wakes them
/// too, so a watcher answers `bleng.closed` instead of waiting out its deadline.
#[derive(Default)]
pub(crate) struct AdapterWatch {
    state: StdMutex<AdapterObservation>,
    changed: Notify,
}

/// One observation and the version that identifies it, so the two can never disagree.
#[derive(Default)]
struct AdapterObservation {
    snapshot: Option<AdapterSnapshot>,
    version: u64,
}

impl AdapterWatch {
    /// Records one observation — the owner's assembly-time snapshot or a lane update — and wakes
    /// every parked pull. One write path means there is exactly one place that decides what a
    /// snapshot is on the wire ([`AdapterSnapshot`]).
    pub(crate) fn track(&self, snapshot: &AdapterSnapshot) {
        {
            let mut state = lock(&self.state);
            state.snapshot = Some(snapshot.clone());
            state.version += 1;
        }
        self.changed.notify_waiters();
    }

    /// Records one observation only if `current_gen` still matches `expected`, preventing a
    /// detached `watch_adapter` task from a retired owner from clobbering a reopened owner.
    pub(crate) fn track_if_generation(
        &self,
        current_gen: &AtomicU64,
        expected: u64,
        snapshot: &AdapterSnapshot,
    ) -> bool {
        {
            let mut state = lock(&self.state);
            if current_gen.load(Ordering::Acquire) != expected {
                return false;
            }
            state.snapshot = Some(snapshot.clone());
            state.version += 1;
        }
        self.changed.notify_waiters();
        true
    }

    /// The newest snapshot and the version that identifies it, read under one lock.
    ///
    /// Returning them together is what keeps a caller from pairing one observation's snapshot with
    /// another observation's version (a `latest()`-then-`version()` pair could do exactly that).
    pub(crate) fn snapshot(&self) -> Option<(AdapterSnapshot, u64)> {
        let state = lock(&self.state);
        state
            .snapshot
            .clone()
            .map(|snapshot| (snapshot, state.version))
    }

    /// A waiter that must be [`Notified::enable`]d before the caller reads the state: `notified()`
    /// alone does not register, and `notify_waiters` only wakes registered waiters.
    pub(crate) fn notice(&self) -> Notified<'_> {
        self.changed.notified()
    }

    /// Wakes parked pulls when the owner retires, so they observe retirement instead of a deadline.
    pub(crate) fn wake(&self) {
        self.changed.notify_waiters();
    }
}
