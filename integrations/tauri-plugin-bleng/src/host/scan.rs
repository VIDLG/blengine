use super::*;

use bleng::{BlengError, StartScanOperation};
use tokio::sync::oneshot;

const SCAN_WAIT_MS: u64 = 10_000;

/// Only bounded scans need an eager waiter. It owns the native wait and forwards the
/// one-shot result independently of the window's deadline or when it claims the lane.
pub(crate) struct ScanTimer {
    receipt: AsyncMutex<oneshot::Receiver<Result<ScanSessionId, BlengError>>>,
    task: tauri::async_runtime::JoinHandle<()>,
}

impl ScanTimer {
    pub(crate) fn start(
        state: &Arc<HostState>,
        owner: &Arc<Bleng>,
        command: Arc<StartScanOperation>,
        delivery: Arc<ScanDelivery>,
        millis: u64,
    ) -> Arc<Self> {
        let (send, receipt) = oneshot::channel();
        let state = Arc::downgrade(state);
        let owner = Arc::downgrade(owner);
        let task = tauri::async_runtime::spawn(async move {
            // A wait deadline leaves the native ticket available, even for a slow start.
            let session = loop {
                match command.wait(SCAN_WAIT_MS).await {
                    Err(BlengError::Timeout) => continue,
                    Err(error) => {
                        let _ = send.send(Err(error));
                        return;
                    }
                    Ok(session) => break session,
                }
            };
            drop(command);
            if send.send(Ok(session)).is_err() || delivery.is_native_ended() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(millis)).await;
            // Bind the stop to the original owner even if the window has reopened.
            if !delivery.is_native_ended()
                && let Some(owner) = owner.upgrade()
                && let Ok(stop) = owner.begin_stop_scan(session)
                && stop.wait(SCAN_WAIT_MS).await.is_ok()
                && let Some(state) = state.upgrade()
                && state
                    .scan_lane()
                    .is_some_and(|lane| Arc::ptr_eq(&lane.delivery, &delivery))
            {
                state.mark_scan_stopped(session);
            }
        });
        Arc::new(Self {
            receipt: AsyncMutex::new(receipt),
            task,
        })
    }

    pub(crate) async fn wait_started(&self, budget: u64) -> Result<ScanSessionId, BlengError> {
        let mut receipt = self.receipt.lock().await;
        tokio::time::timeout(Duration::from_millis(budget), &mut *receipt)
            .await
            .map_err(|_| BlengError::Timeout)?
            .map_err(|_| BlengError::WorkerStopped)?
    }

    pub(super) fn abort(&self) {
        self.task.abort();
    }
}

impl Drop for ScanTimer {
    fn drop(&mut self) {
        self.abort();
    }
}

/// A running scan: its session, plus the lane a `scan_next` pull reads.
///
/// The handle is shared because the command clones it out and awaits *outside* the bookkeeping
/// lock. That is also what makes a second concurrent pull a typed `busy` instead of a deadlock:
/// the host lane owns the single-consumer guard.
pub(crate) struct ScanLane {
    pub(crate) session: ScanSessionId,
    pub(crate) delivery: Arc<ScanDelivery>,
    /// `true` once `detach_scan` detached local observation; control metadata (`session`) stays
    /// installed so `status().scan` remains accurate and `begin_scan_stop` still stops the radio.
    detached: AtomicBool,
    /// `true` once `begin_scan_stop` (or the auto-stop timer) received a successful stop receipt.
    stop_confirmed: AtomicBool,
    /// Cancels the bounded-scan auto-stop timer if the scan stops or the owner retires early.
    stop_timer: Option<Arc<ScanTimer>>,
}

impl ScanLane {
    pub(crate) fn is_detached(&self) -> bool {
        self.detached.load(Ordering::Acquire)
    }

    pub(crate) fn is_stop_confirmed(&self) -> bool {
        self.stop_confirmed.load(Ordering::Acquire)
    }

    /// Overflow and local observation failure do not stop the native scan.
    pub(crate) fn is_natively_ended(&self) -> bool {
        self.is_stop_confirmed() || self.delivery.is_native_ended()
    }

    pub(super) fn abort_timer(&self) {
        if let Some(timer) = &self.stop_timer {
            timer.abort();
        }
    }
}

impl HostState {
    /// Install the confirmed lane without restarting its timer or replacing a live newer scan.
    pub(crate) fn install_scan(
        self: &Arc<Self>,
        session: ScanSessionId,
        delivery: Arc<ScanDelivery>,
        stop_timer: Option<Arc<ScanTimer>>,
    ) {
        let lane = Arc::new(ScanLane {
            session,
            delivery: Arc::clone(&delivery),
            detached: AtomicBool::new(false),
            stop_confirmed: AtomicBool::new(false),
            stop_timer,
        });
        let mut detach_now = false;
        let mut rejected_stale = false;
        let previous = {
            let mut guard = lock(&self.scan);
            if self.is_retired() {
                detach_now = true;
                None
            } else if let Some(existing) = guard.as_ref()
                && existing.session != session
                && !existing.is_natively_ended()
                && !delivery.is_scanning()
            {
                rejected_stale = true;
                None
            } else {
                guard.replace(Arc::clone(&lane))
            }
        };
        if detach_now {
            delivery.detach();
            return;
        }
        if rejected_stale {
            return;
        }
        if let Some(previous) = previous {
            previous.abort_timer();
        }
    }

    pub(crate) fn scan_lane(&self) -> Option<Arc<ScanLane>> {
        lock(&self.scan).clone()
    }

    /// Takes the lane only when it is the scan the caller named, so a bounded scan never stops
    /// a newer one. Drops `self.scan` before aborting the timer.
    pub(crate) fn take_scan_if(&self, session: ScanSessionId) -> Option<Arc<ScanLane>> {
        let taken = {
            let mut guard = lock(&self.scan);
            match guard.as_ref() {
                Some(lane) if lane.session == session => guard.take(),
                _ => None,
            }
        };
        if let Some(ref lane) = taken {
            lane.abort_timer();
        }
        taken
    }

    /// Marks the active scan session as natively stopped; retires `HostState.scan` immediately if
    /// local observation was already detached (leaving non-detached scans intact so `scan_next`
    /// can still drain the `Ended` event).
    pub(crate) fn mark_scan_stopped(&self, session: ScanSessionId) {
        let Some(lane) = self.scan_lane() else {
            return;
        };
        if lane.session != session {
            return;
        }
        lane.stop_confirmed.store(true, Ordering::SeqCst);
        if lane.detached.load(Ordering::SeqCst) {
            self.take_scan_if(session);
        }
    }

    /// Detaches the active scan lane locally when it matches `expected` (or any active lane when
    /// `expected` is `None`). Does not stop scanning on the radio and preserves `HostState.scan`
    /// control metadata while scanning is still live so `status().scan` stays accurate and
    /// `begin_scan_stop` still succeeds.
    pub(crate) fn detach_scan_if(&self, expected: Option<ScanSessionId>) {
        let target = {
            let guard = lock(&self.scan);
            match guard.as_ref() {
                Some(lane) if expected.is_none_or(|session| lane.session == session) => {
                    Some(Arc::clone(lane))
                }
                _ => None,
            }
        };
        let Some(lane) = target else {
            return;
        };
        if lane.is_natively_ended() {
            self.take_scan_if(lane.session);
            lane.delivery.detach();
            return;
        }
        lane.detached.store(true, Ordering::SeqCst);
        lane.delivery.detach();
        if lane.is_natively_ended() {
            self.take_scan_if(lane.session);
        }
    }
}

#[cfg(test)]
#[path = "scan_tests.rs"]
mod tests;
