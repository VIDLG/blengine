//! Platform-neutral multi-slot token registry for retained native owners.
//!
//! Multiple React Native roots (or explicit `createBlengCentral()` instances) can retain owners
//! concurrently without overwriting or retiring each other; retiring one token never touches any
//! other retained owner.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// `retire` found no retained owner in the process.
#[cfg(any(target_os = "android", target_os = "ios", target_os = "macos", test))]
pub(super) const NOT_HELD: i32 = 1;
/// `retire` presented a token that does not match any active retention.
#[cfg(any(target_os = "android", target_os = "ios", target_os = "macos", test))]
pub(super) const STALE_TOKEN: i32 = 4;

/// One retained value and the token that owns it.
pub(super) struct Retained<T> {
    #[allow(dead_code)]
    pub(super) token: i64,
    pub(super) value: T,
}

/// The outcome of retiring by token.
pub(super) enum Taken<T> {
    /// The token owned the retention; the caller now owns the value and must close it.
    Retired(Retained<T>),
    NotHeld,
    Stale,
}

/// A multi-slot token-keyed retention registry.
pub(super) struct Registry<T> {
    next_token: AtomicI64,
    slots: OnceLock<Mutex<HashMap<i64, T>>>,
}

impl<T> Registry<T> {
    pub(super) const fn new() -> Self {
        Self {
            next_token: AtomicI64::new(1),
            slots: OnceLock::new(),
        }
    }

    fn slots(&self) -> MutexGuard<'_, HashMap<i64, T>> {
        let mutex = self.slots.get_or_init(|| Mutex::new(HashMap::new()));
        match mutex.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Retains `value` under a fresh non-wrapping token only if `allow(&value)` holds while the
    /// registry lock is held. Returns `None` when rejected so closed/retiring owners cannot slip
    /// into the registry across a concurrent shutdown.
    pub(super) fn retain_unique_if(
        &self,
        value: T,
        same: impl Fn(&T, &T) -> bool,
        allow: impl FnOnce(&T) -> bool,
    ) -> Option<i64> {
        let mut slots = self.slots();
        if !allow(&value) {
            return None;
        }
        if let Some((&token, _)) = slots.iter().find(|(_, current)| same(current, &value)) {
            return Some(token);
        }
        let token = self.allocate_token();
        slots.insert(token, value);
        Some(token)
    }

    /// Retains `value` under a fresh non-wrapping token unless an identical value (`same`) is
    /// already retained, in which case its existing token is returned without replacing or
    /// retiring any other retained value.
    #[cfg(test)]
    pub(super) fn retain_unique(&self, value: T, same: impl Fn(&T, &T) -> bool) -> i64 {
        self.retain_unique_if(value, same, |_| true)
            .expect("unconditional retain_unique always allows")
    }

    fn allocate_token(&self) -> i64 {
        self.next_token
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |token| {
                token.checked_add(1)
            })
            .expect("retention token space exhausted")
    }

    /// Removes the retention owned by `token`.
    pub(super) fn take(&self, token: i64) -> Taken<T> {
        let mut slots = self.slots();
        if slots.is_empty() {
            return Taken::NotHeld;
        }
        match slots.remove(&token) {
            Some(value) => Taken::Retired(Retained { token, value }),
            None => Taken::Stale,
        }
    }
}

#[cfg(test)]
#[path = "../tests/lifetime.rs"]
mod tests;
