use super::*;
use bleng_core::{ConnectionEndReason, NotificationEndReason};
use std::task::{Context, Poll, Waker};

/// Maximum unconsumed operation submissions retained per window.
const MAX_PENDING_SUBMISSIONS: usize = 256;

/// Age after which an unwaited, untouched submission may be pruned when the table is at capacity.
const ABANDONED_SUBMISSION_TTL: Duration = Duration::from_secs(300);

/// Maximum bond progress lanes retained per window.
const MAX_BOND_LANES: usize = 32;

/// Bookkeeping for one unconsumed submission.
struct SubmissionSlot {
    submitted: Submitted,
    owner_webview: Option<String>,
    last_touched: Instant,
    active_waits: usize,
    wait_epoch: u64,
}

/// All pending submissions plus in-flight pre-submit reservations.
#[derive(Default)]
pub(super) struct SubmissionTable {
    entries: HashMap<u64, SubmissionSlot>,
    reserved: usize,
}

// The end is retained, unlike the operation result. Poll once without waiting. Pending,
// observation errors and owner closure do not prove that the link disconnected.
fn has_retained_disconnect(lane: &bleng::lanes::ConnectionLane) -> bool {
    let mut end = std::pin::pin!(lane.next_end());
    let Poll::Ready(Ok(end)) = end.as_mut().poll(&mut Context::from_waker(Waker::noop())) else {
        return false;
    };
    matches!(
        end.reason,
        ConnectionEndReason::Requested | ConnectionEndReason::Unrequested
    )
}

impl SubmissionTable {
    pub(super) fn drain(&mut self) -> Vec<Submitted> {
        self.reserved = 0;
        self.entries
            .drain()
            .map(|(_, slot)| slot.submitted)
            .collect()
    }

    fn total_slots(&self) -> usize {
        self.entries.len() + self.reserved
    }

    /// A TTL is not evidence of native teardown. Keep the only claim on a possible live
    /// resource until a typed wait consumes it or the owner retires, even at capacity.
    fn prune_locked(&mut self, ttl: Duration) -> Vec<Submitted> {
        let now = Instant::now();
        let mut stale_ids = Vec::new();
        for (&id, slot) in &self.entries {
            if slot.active_waits > 0 {
                continue;
            }
            let expired = now.saturating_duration_since(slot.last_touched) >= ttl;
            let removable = match &slot.submitted {
                Submitted::Connect { command, lane } => {
                    expired
                        && (has_retained_disconnect(lane)
                            || (command.has_definitive_failure() && !lane.is_connected()))
                }
                Submitted::EnableSubscription {
                    command, delivery, ..
                } => {
                    expired
                        && ((command.has_definitive_failure()
                            && delivery.observed_subscription_id().is_none())
                            || matches!(
                                delivery.native_end_reason(),
                                Some(
                                    NotificationEndReason::Disabled
                                        | NotificationEndReason::ConnectionClosed
                                        | NotificationEndReason::GattInvalidated
                                )
                            ))
                }
                Submitted::ScanStart { delivery, .. } => expired && delivery.is_native_ended(),
                Submitted::Plain(_)
                | Submitted::DiscoverGatt { .. }
                | Submitted::RefreshGatt { .. }
                | Submitted::StopScan { .. }
                | Submitted::DisableSubscription { .. } => expired,
            };
            if removable {
                stale_ids.push(id);
            }
        }
        let mut removed = Vec::with_capacity(stale_ids.len());
        for id in stale_ids {
            if let Some(slot) = self.entries.remove(&id) {
                removed.push(slot.submitted);
            }
        }
        removed
    }
}

/// RAII capacity reservation acquired before submitting a native operation to `bleng`.
///
/// Rolls back automatically on drop if native submission fails or is cancelled before commit.
pub(crate) struct SubmissionReservation<'a> {
    state: &'a HostState,
    generation: u64,
    owner_webview: Option<String>,
    committed: bool,
}

impl SubmissionReservation<'_> {
    pub(crate) fn commit(mut self, submitted: Submitted) -> CommandResult<u64> {
        {
            let mut table = lock(&self.state.submissions);
            self.committed = true;
            if self.state.owner_generation() == self.generation && !self.state.is_retired() {
                table.reserved -= 1;
                let operation = self.state.next_operation();
                table.entries.insert(
                    operation,
                    SubmissionSlot {
                        submitted,
                        owner_webview: self.owner_webview.take(),
                        last_touched: Instant::now(),
                        active_waits: 0,
                        wait_epoch: 0,
                    },
                );
                return Ok(operation);
            }
        }
        detach_submitted(&submitted);
        Err(Failure::shutting_down())
    }
}

impl Drop for SubmissionReservation<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let mut table = lock(&self.state.submissions);
            if self.generation == self.state.owner_generation() {
                table.reserved -= 1;
            }
        }
    }
}

/// RAII marker tracking one active `wait_*` call on a submission slot.
///
/// Keeps the submission protected from idle pruning while awaited and lets `finish_submission`
/// distinguish a concurrent secondary wait seeing `bleng.operation_result_consumed` from an
/// already-consumed slot with no overlapping wait.
pub(crate) struct WaitGuard {
    state: Arc<HostState>,
    generation: u64,
    operation: u64,
    had_concurrent_wait: bool,
    wait_epoch: u64,
    finished: bool,
}

impl WaitGuard {
    /// Keep the claim and publication together if the invoking webview disappears. Only
    /// the primary waiter may spawn, so these tasks are bounded by the submission table.
    pub(crate) async fn wait_and_install<T, V>(
        self,
        command: Arc<bleng::Operation<T>>,
        budget: u64,
        install: impl FnOnce(&Arc<HostState>, T) -> V + Send + 'static,
    ) -> CommandResult<V>
    where
        T: Send + 'static,
        V: Send + 'static,
    {
        self.wait_and_install_with(
            command.kind(),
            async move { command.wait(budget).await },
            install,
        )
        .await
    }

    /// Cancel-safe generic wait (`Plain`, `StopScan`, `DisableSubscription`) so dropping a
    /// webview IPC future never abandons host-side scan/subscription retirement.
    pub(crate) async fn wait_generic(
        self,
        pending: Arc<dyn crate::pending::Pending>,
        budget: u64,
        completion: GenericCompletion,
    ) -> CommandResult<serde_json::Value> {
        let kind = pending.cancel_handle().kind();
        if self.had_concurrent_wait {
            return Err(Failure::terminal(
                kind,
                bleng::BlengError::OperationResultConsumed,
            ));
        }
        tauri::async_runtime::spawn(async move {
            let result = pending.wait(budget).await;
            let state = Arc::clone(&self.state);
            let owner = lock(&state.owner);
            if owner.live.is_none() || state.owner_generation() != self.generation {
                return Err(Failure::shutting_down());
            }
            state.finish_generic_wait(self, completion, result)
        })
        .await
        .map_err(|_| Failure::host(bleng::BlengError::WorkerStopped))?
    }

    pub(crate) async fn wait_and_install_with<T, V>(
        self,
        kind: bleng_core::OperationKind,
        wait: impl Future<Output = Result<T, bleng::BlengError>> + Send + 'static,
        install: impl FnOnce(&Arc<HostState>, T) -> V + Send + 'static,
    ) -> CommandResult<V>
    where
        T: Send + 'static,
        V: Send + 'static,
    {
        if self.had_concurrent_wait {
            return Err(Failure::terminal(
                kind,
                bleng::BlengError::OperationResultConsumed,
            ));
        }
        tauri::async_runtime::spawn(async move {
            let result = wait.await.map_err(|error| Failure::terminal(kind, error));
            let state = Arc::clone(&self.state);
            // Serialize the generation check and installation with take_owner and reopen.
            let owner = lock(&state.owner);
            if owner.live.is_none() || state.owner_generation() != self.generation {
                return Err(Failure::shutting_down());
            }
            let value = state.finish_submission(self, result)?;
            Ok(install(&state, value))
        })
        .await
        .map_err(|_| Failure::host(bleng::BlengError::WorkerStopped))?
    }
}

impl Drop for WaitGuard {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let mut table = lock(&self.state.submissions);
        if let Some(slot) = table.entries.get_mut(&self.operation) {
            slot.active_waits = slot.active_waits.saturating_sub(1);
            slot.last_touched = Instant::now();
        }
    }
}

pub(super) fn detach_submitted(submitted: &Submitted) {
    match submitted {
        Submitted::ScanStart {
            delivery, timer, ..
        } => {
            if let Some(timer) = timer {
                timer.abort();
            }
            delivery.detach();
        }
        Submitted::EnableSubscription { delivery, .. } => delivery.detach(),
        Submitted::Plain(_)
        | Submitted::DiscoverGatt { .. }
        | Submitted::RefreshGatt { .. }
        | Submitted::Connect { .. }
        | Submitted::StopScan { .. }
        | Submitted::DisableSubscription { .. } => {}
    }
}

impl HostState {
    fn next_operation(&self) -> u64 {
        self.next_operation.fetch_add(1, Ordering::Relaxed)
    }

    /// Reserves a submission slot before submitting native work to `bleng`.
    ///
    /// Checks `is_retired()` and capacity under the submission lock so a full or retiring host
    /// never dispatches an unhandleable native operation. When at capacity, prunes ended unwaited
    /// scans and expired abandoned submissions before rejecting.
    #[cfg(test)]
    pub(crate) fn reserve_submission(
        &self,
        owner: &Arc<Bleng>,
    ) -> CommandResult<SubmissionReservation<'_>> {
        self.reserve_submission_for_webview(owner, None)
    }

    pub(crate) fn reserve_submission_for_webview(
        &self,
        owner: &Arc<Bleng>,
        owner_webview: Option<&str>,
    ) -> CommandResult<SubmissionReservation<'_>> {
        let generation = {
            let slot = lock(&self.owner);
            if !slot
                .live
                .as_ref()
                .is_some_and(|live| Arc::ptr_eq(live, owner))
            {
                return Err(Failure::shutting_down());
            }
            self.owner_generation.load(Ordering::Acquire)
        };
        let mut pruned = Vec::new();
        let reserved = {
            let mut table = lock(&self.submissions);
            if self.is_retired() || self.owner_generation() != generation {
                Err(Failure::shutting_down())
            } else {
                if table.total_slots() >= MAX_PENDING_SUBMISSIONS {
                    pruned = table.prune_locked(ABANDONED_SUBMISSION_TTL);
                }
                if table.total_slots() >= MAX_PENDING_SUBMISSIONS {
                    Err(Failure::too_many_submissions())
                } else {
                    table.reserved += 1;
                    Ok(SubmissionReservation {
                        state: self,
                        generation,
                        owner_webview: owner_webview.map(str::to_owned),
                        committed: false,
                    })
                }
            }
        };
        for submitted in pruned {
            detach_submitted(&submitted);
        }
        reserved
    }

    /// Exercise the capacity path without sleeping for the production TTL.
    #[cfg(test)]
    pub(crate) fn prune_submissions_older_than(&self, ttl: Duration) -> usize {
        let pruned = lock(&self.submissions).prune_locked(ttl);
        let count = pruned.len();
        for submitted in pruned {
            detach_submitted(&submitted);
        }
        count
    }

    /// Looking up a stop target must not discard unread start receipts.
    pub(crate) fn pending_scan_session(&self) -> Option<ScanSessionId> {
        lock(&self.submissions)
            .entries
            .values()
            .find_map(|slot| match &slot.submitted {
                Submitted::ScanStart { delivery, .. } if !delivery.is_native_ended() => {
                    delivery.observed_scan_id()
                }
                _ => None,
            })
    }

    /// Retire abandoned, natively ended starts only when replacing a scan.
    pub(crate) fn prune_ended_scan_starts(&self) {
        let mut stale_deliveries = Vec::new();
        {
            let mut table = lock(&self.submissions);
            table.entries.retain(|_, slot| {
                let Submitted::ScanStart { delivery, .. } = &slot.submitted else {
                    return true;
                };
                if slot.active_waits == 0 && delivery.is_native_ended() {
                    stale_deliveries.push(Arc::clone(delivery));
                    return false;
                }
                true
            });
        }
        for delivery in stale_deliveries {
            delivery.detach();
        }
    }

    /// Starts an active `wait_*` on one submission after verifying it matches `verb`, keeping
    /// it protected from idle pruning while awaited and never bumping `wait_epoch` on a mismatched
    /// verb or invalid timeout.
    #[cfg(test)]
    pub(crate) fn begin_wait_matching<T>(
        self: &Arc<Self>,
        operation: u64,
        verb: &'static str,
        extract: impl FnOnce(Submitted) -> Result<T, bleng_core::OperationKind>,
    ) -> Result<(WaitGuard, T), Failure> {
        self.begin_wait_matching_for_webview(operation, None, verb, extract)
    }

    pub(crate) fn begin_wait_matching_for_webview<T>(
        self: &Arc<Self>,
        operation: u64,
        owner_webview: Option<&str>,
        verb: &'static str,
        extract: impl FnOnce(Submitted) -> Result<T, bleng_core::OperationKind>,
    ) -> Result<(WaitGuard, T), Failure> {
        let mut table = lock(&self.submissions);
        let generation = self.owner_generation();
        if self.is_retired() {
            return Err(Failure::shutting_down());
        }
        let Some(slot) = table.entries.get_mut(&operation) else {
            return Err(Failure::unknown_operation(operation));
        };
        if slot.owner_webview.as_deref() != owner_webview {
            return Err(Failure::unknown_operation(operation));
        }
        let extracted = extract(slot.submitted.clone())
            .map_err(|kind| Failure::wrong_operation(operation, kind, verb))?;
        let had_concurrent_wait = slot.active_waits > 0;
        slot.active_waits += 1;
        slot.wait_epoch = slot.wait_epoch.wrapping_add(1);
        let wait_epoch = slot.wait_epoch;
        slot.last_touched = Instant::now();
        Ok((
            WaitGuard {
                state: Arc::clone(self),
                generation,
                operation,
                had_concurrent_wait,
                wait_epoch,
                finished: false,
            },
            extracted,
        ))
    }

    /// One submission by the id the window was given, or the typed "unknown" failure.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn submission_or_unknown(&self, operation: u64) -> Result<Submitted, Failure> {
        self.submission_or_unknown_for_webview(operation, None)
    }

    pub(crate) fn submission_or_unknown_for_webview(
        &self,
        operation: u64,
        owner_webview: Option<&str>,
    ) -> Result<Submitted, Failure> {
        let mut table = lock(&self.submissions);
        let Some(slot) = table.entries.get_mut(&operation) else {
            return Err(Failure::unknown_operation(operation));
        };
        if slot.owner_webview.as_deref() != owner_webview {
            return Err(Failure::unknown_operation(operation));
        }
        slot.last_touched = Instant::now();
        Ok(slot.submitted.clone())
    }

    /// Spends one submission id once its wait is over for good, releasing `wait_guard` atomically.
    ///
    /// A caller's deadline is **not** terminal: the operation is still in flight, so the id
    /// survives for retry or `cancel_operation`. For `bleng.operation_result_consumed`, the slot
    /// is only retired when no concurrent wait overlapped (`!had_concurrent_wait`,
    /// `active_waits == 0`, and `wait_epoch` unchanged), preventing a racing secondary waiter
    /// from deleting a slot whose primary waiter timed out and restored its ticket.
    pub(crate) fn finish_submission<T>(
        &self,
        mut wait_guard: WaitGuard,
        result: Result<T, Failure>,
    ) -> Result<T, Failure> {
        let operation = wait_guard.operation;
        wait_guard.finished = true;
        let removed = {
            let mut table = lock(&self.submissions);
            if let Some(slot) = table.entries.get_mut(&operation) {
                slot.active_waits = slot.active_waits.saturating_sub(1);
                slot.last_touched = Instant::now();
            }
            match &result {
                Err(failure) if is_caller_deadline(failure) => None,
                Err(failure) if failure.code == "bleng.operation_result_consumed" => {
                    let should_remove = !wait_guard.had_concurrent_wait
                        && table.entries.get(&operation).is_some_and(|slot| {
                            slot.active_waits == 0 && slot.wait_epoch == wait_guard.wait_epoch
                        });
                    if should_remove {
                        table.entries.remove(&operation)
                    } else {
                        None
                    }
                }
                _ => table.entries.remove(&operation),
            }
        };
        drop(removed);
        result
    }

    #[cfg(test)]
    pub(crate) fn put_bond_lane(
        &self,
        generation: u64,
        operation: u64,
        lane: Arc<BondProgressDelivery>,
    ) -> CommandResult<()> {
        self.put_bond_lane_for_webview(generation, operation, None, lane)
    }

    pub(crate) fn put_bond_lane_for_webview(
        &self,
        generation: u64,
        operation: u64,
        owner_webview: Option<&str>,
        lane: Arc<BondProgressDelivery>,
    ) -> CommandResult<()> {
        let mut guard = lock(&self.bond_lanes);
        if self.is_retired() || self.owner_generation() != generation {
            return Err(Failure::shutting_down());
        }
        while guard.len() >= MAX_BOND_LANES {
            let Some(&oldest) = guard.keys().min() else {
                break;
            };
            guard.remove(&oldest);
        }
        guard.insert(
            operation,
            BondLaneEntry {
                lane,
                owner_webview: owner_webview.map(str::to_owned),
            },
        );
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn bond_lane(&self, operation: u64) -> Option<Arc<BondProgressDelivery>> {
        self.bond_lane_for_webview(operation, None)
    }

    pub(crate) fn bond_lane_for_webview(
        &self,
        operation: u64,
        owner_webview: Option<&str>,
    ) -> Option<Arc<BondProgressDelivery>> {
        lock(&self.bond_lanes)
            .get(&operation)
            .filter(|entry| entry.owner_webview.as_deref() == owner_webview)
            .map(|entry| Arc::clone(&entry.lane))
    }

    pub(crate) fn retire_bond_lane(&self, operation: u64) {
        lock(&self.bond_lanes).remove(&operation);
    }

    /// Spends a generic wait's id, and settles any subscription disable or scan stop completion.
    ///
    /// Both tables this rule touches live here, so the rule does too. A caller deadline is not a
    /// completion: the disable may still finish, and a failed disable on a live link leaves the
    /// subscription open and still pullable.
    pub(crate) fn finish_generic_wait<T>(
        &self,
        wait_guard: WaitGuard,
        completion: GenericCompletion,
        result: Result<T, Failure>,
    ) -> Result<T, Failure> {
        let finished = self.finish_submission(wait_guard, result);
        match completion {
            GenericCompletion::Plain => {}
            GenericCompletion::DisableSubscription(subscription) => {
                if finished.is_ok() {
                    self.retire_subscription_and_detach(subscription);
                } else if let Err(ref failure) = finished
                    && !is_caller_deadline(failure)
                {
                    self.retire_subscription_if_draining(subscription);
                }
            }
            GenericCompletion::StopScan(session) => {
                if finished.is_ok() {
                    self.mark_scan_stopped(session);
                }
            }
        }
        finished
    }
}
/// A caller's own budget expiring or an invalid timeout must not remove the submission entry while
/// the operation is still in flight.
fn is_caller_deadline(failure: &Failure) -> bool {
    failure.code == "bleng.timeout" || failure.code == "invalid_timeout"
}
