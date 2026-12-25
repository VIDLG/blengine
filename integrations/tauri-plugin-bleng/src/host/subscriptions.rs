//! Subscription bookkeeping, draining eviction, and link/GATT invalidation coupling.

use super::links::GattEpoch;
use super::*;

/// Maximum ended subscriptions retained for backlog draining across all links and sessions.
const MAX_DRAINING_SUBSCRIPTIONS: usize = 64;

/// One subscription as this window knows it: the reported mode, the pull lane, the ids every later
/// pull or disable must name, and local lifecycle state.
#[derive(Clone)]
pub(crate) struct SubscriptionEntry {
    pub(crate) actual_mode: Option<NotificationMode>,
    pub(crate) delivery: Arc<NotificationDelivery>,
    pub(crate) target: SubscriptionTarget,
    /// `true` once `detach_subscription` ended local observation; `target` stays so
    /// `begin_disable_subscription` can still disable the remote CCCD.
    pub(crate) detached: bool,
    /// Retirement order after link end or session invalidation. Draining rows are not live.
    pub(crate) draining_since: Option<u64>,
}

impl HostState {
    /// Evicts oldest draining subscriptions past `MAX_DRAINING_SUBSCRIPTIONS`,
    /// returning their delivery lanes so the caller can detach them outside the map lock.
    fn evict_draining_locked(
        map: &mut HashMap<u64, SubscriptionEntry>,
    ) -> Vec<Arc<NotificationDelivery>> {
        let mut draining: Vec<(u64, u64)> = map
            .iter()
            .filter_map(|(&id, entry)| entry.draining_since.map(|seq| (seq, id)))
            .collect();
        if draining.len() <= MAX_DRAINING_SUBSCRIPTIONS {
            return Vec::new();
        }
        draining.sort_unstable();
        let excess = draining.len() - MAX_DRAINING_SUBSCRIPTIONS;
        let mut evicted = Vec::with_capacity(excess);
        for (_, id) in draining.into_iter().take(excess) {
            if let Some(entry) = map.remove(&id) {
                evicted.push(entry.delivery);
            }
        }
        evicted
    }

    /// Marks all subscriptions belonging to a now-ended link as disconnected-draining, removing
    /// any whose observation was already detached and evicting oldest draining entries past the cap.
    pub(crate) fn mark_connection_subscriptions_disconnected(&self, connection: u64) {
        self.drain_subscriptions(None, connection, None);
    }

    pub(super) fn drain_subscriptions(
        &self,
        expected_generation: Option<u64>,
        connection: u64,
        epoch: Option<GattEpoch>,
    ) {
        let to_detach = {
            let mut guard = lock(&self.subscriptions);
            if expected_generation.is_some_and(|expected| self.owner_generation() != expected) {
                return;
            }
            self.drain_locked(&mut guard, |_, target| {
                target.connection == connection
                    && epoch.is_none_or(|epoch| epoch.supersedes(target.session))
            })
        };
        for delivery in to_detach {
            delivery.detach();
        }
    }

    fn drain_locked(
        &self,
        entries: &mut HashMap<u64, SubscriptionEntry>,
        ended: impl Fn(u64, SubscriptionTarget) -> bool,
    ) -> Vec<Arc<NotificationDelivery>> {
        let mut detached = Vec::new();
        entries.retain(|&id, entry| {
            if entry.draining_since.is_some() {
                return true;
            }
            // An unsolicited Service Changed or disable can arrive without an IPC wait.
            // Inspect the native fact without taking the pull cursor or consuming its backlog.
            let native = entry.delivery.native_end_reason();
            if native == Some(bleng_core::NotificationEndReason::GattInvalidated) {
                self.links.advance_gatt(
                    entry.target.connection,
                    GattEpoch {
                        session: entry.target.session,
                        invalidated: true,
                    },
                    None,
                );
            }
            if native.is_none() && !ended(id, entry.target) {
                return true;
            }
            if entry.detached {
                detached.push(Arc::clone(&entry.delivery));
                return false;
            }
            entry
                .draining_since
                .get_or_insert_with(|| self.next_draining_seq.fetch_add(1, Ordering::Relaxed));
            true
        });
        detached.extend(Self::evict_draining_locked(entries));
        detached
    }

    /// Installs the subscription lane a confirmed enable came with.
    pub(crate) fn install_subscription(&self, subscription: u64, entry: SubscriptionEntry) {
        let target = entry.target;
        let to_detach = {
            let mut guard = lock(&self.subscriptions);
            if self.is_retired() {
                vec![entry.delivery]
            } else {
                let replaced = guard.insert(subscription, entry);
                // The engine permits only one active subscription per target. Receipt order
                // can differ from admission order, so compare ids, not insertion times.
                let epoch = self.links.epoch(target.connection);
                let newest = guard
                    .iter()
                    .filter_map(|(&id, row)| (row.target == target).then_some(id))
                    .max();
                let mut removed = self.drain_locked(&mut guard, |id, candidate| {
                    candidate == target
                        && (Some(id) != newest
                            || epoch.is_none_or(|epoch| epoch.supersedes(target.session)))
                });
                if let Some(old) = replaced {
                    removed.push(old.delivery);
                }
                removed
            }
        };
        for delivery in to_detach {
            delivery.detach();
        }
    }

    pub(crate) fn retire_subscription(&self, subscription: u64) {
        lock(&self.subscriptions).remove(&subscription);
    }

    pub(crate) fn retire_subscription_and_detach(&self, subscription: u64) {
        let removed = lock(&self.subscriptions).remove(&subscription);
        if let Some(entry) = removed {
            entry.delivery.detach();
        }
    }

    pub(crate) fn retire_subscription_if_draining(&self, subscription: u64) {
        let removed = {
            let mut guard = lock(&self.subscriptions);
            if guard.get(&subscription).is_some_and(|entry| {
                entry.draining_since.is_some() || entry.delivery.is_native_ended()
            }) {
                guard.remove(&subscription)
            } else {
                None
            }
        };
        if let Some(entry) = removed {
            entry.delivery.detach();
        }
    }

    /// Detaches local observation without removing control metadata (`target`) for a live
    /// subscription, so subsequent `begin_disable_subscription` still disables the remote CCCD.
    /// For an already-disconnected draining entry, removes the entry completely.
    pub(crate) fn detach_subscription(&self, subscription: u64) {
        let delivery = {
            let mut guard = lock(&self.subscriptions);
            match guard.get_mut(&subscription) {
                Some(entry)
                    if entry.draining_since.is_some() || entry.delivery.is_native_ended() =>
                {
                    guard.remove(&subscription).map(|e| e.delivery)
                }
                Some(entry) => {
                    entry.detached = true;
                    Some(Arc::clone(&entry.delivery))
                }
                None => None,
            }
        };
        if let Some(delivery) = delivery {
            delivery.detach();
        }
    }

    /// The entry *without* removing it: a pull awaits outside the lock, and a terminal stays
    /// readable until the caller retires the subscription.
    pub(crate) fn subscription(&self, subscription: u64) -> Option<SubscriptionEntry> {
        lock(&self.subscriptions).get(&subscription).cloned()
    }

    pub(crate) fn subscription_views(&self) -> Vec<SubscriptionView> {
        let mut guard = lock(&self.subscriptions);
        let removed = self.drain_locked(&mut guard, |_, target| {
            self.links
                .epoch(target.connection)
                .is_none_or(|epoch| epoch.supersedes(target.session))
        });
        let mut entries: Vec<_> = guard
            .iter()
            .filter(|(_, entry)| entry.draining_since.is_none())
            .map(|(id, entry)| (*id, entry.actual_mode))
            .collect();
        drop(guard);
        for delivery in removed {
            delivery.detach();
        }
        entries.sort_unstable_by_key(|(id, _)| *id);
        entries
            .into_iter()
            .map(|(id, actual_mode)| SubscriptionView {
                subscription: id.to_string(),
                actual_mode,
            })
            .collect()
    }
}
