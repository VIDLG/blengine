//! Process-lease, gate, and disposal coordination for the Android BLE seam.
//!
//! One [`SeamLifetime`] belongs to one [`crate::backend::AndroidBackend`]. It owns the process
//! lease, the reentrant command/scan gates, and the ordered teardown (state retirement, worker
//! joins, gate barriers, final native sweep). The backend itself only dispatches commands and
//! drives the per-link state machine.

use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock, RwLockReadGuard};

use bleng_backend_kit::lease::ProcessLease;
use bleng_backend_kit::timer::TimerService;
use bleng_core::BackendError;

use crate::jni_bridge;
use crate::model::Shared;

thread_local! {
    // Android emutls lacks native `#[thread_local]`, triggering Clippy's lint on `const { ... }`.
    // Tracks per-instance re-entry depth so nested `command_guard()` calls on the same instance
    // never re-acquire a writer-preferring `RwLock::read()` and deadlock against a concurrent
    // `dispose()` waiting on `RwLock::write()`.
    #[allow(clippy::missing_const_for_thread_local)]
    static COMMAND_GATE_STACK: RefCell<Vec<(usize, usize)>> = const { RefCell::new(Vec::new()) };
    // Tracks per-instance re-entry depth for `scan_guard()` so `on_event` callbacks firing
    // synchronously inside `start_scan` / `stop_scan` never self-deadlock on the scan gate.
    #[allow(clippy::missing_const_for_thread_local)]
    static SCAN_GATE_STACK: RefCell<Vec<(usize, usize)>> = const { RefCell::new(Vec::new()) };
}

/// Process-unique key for one `SeamLifetime`, used to scope the thread-local re-entry stacks.
static NEXT_INSTANCE_KEY: AtomicUsize = AtomicUsize::new(1);

#[derive(Clone, Copy)]
enum GateKind {
    Command,
    Scan,
}

struct LeaseReleaseState {
    active_commands: usize,
    active_scans: usize,
    disposal_complete: bool,
    deferred_sweep_in_progress: bool,
    lease: Option<ProcessLease>,
}

impl LeaseReleaseState {
    fn new(lease: Option<ProcessLease>) -> Self {
        Self {
            active_commands: 0,
            active_scans: 0,
            disposal_complete: false,
            deferred_sweep_in_progress: false,
            lease,
        }
    }
}

struct DeferredSweepGuard<'a> {
    lifetime: &'a SeamLifetime,
}

impl Drop for DeferredSweepGuard<'_> {
    fn drop(&mut self) {
        let mut gate = self
            .lifetime
            .lease_release
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        gate.deferred_sweep_in_progress = false;
        self.lifetime.lease_released_cv.notify_all();
    }
}

fn try_enter_nested(kind: GateKind, key: usize) -> bool {
    let bump = |stack: &RefCell<Vec<(usize, usize)>>| {
        let mut stack = stack.borrow_mut();
        if let Some((_, depth)) = stack.iter_mut().rev().find(|(k, _)| *k == key) {
            *depth += 1;
            true
        } else {
            false
        }
    };
    match kind {
        GateKind::Command => COMMAND_GATE_STACK.with(bump),
        GateKind::Scan => SCAN_GATE_STACK.with(bump),
    }
}

fn push_fresh(kind: GateKind, key: usize) {
    match kind {
        GateKind::Command => COMMAND_GATE_STACK.with(|stack| stack.borrow_mut().push((key, 1))),
        GateKind::Scan => SCAN_GATE_STACK.with(|stack| stack.borrow_mut().push((key, 1))),
    }
}

fn leave_stack(kind: GateKind, key: usize) {
    let leave = |stack: &RefCell<Vec<(usize, usize)>>| {
        let mut stack = stack.borrow_mut();
        if let Some(pos) = stack.iter().rposition(|(k, _)| *k == key) {
            if stack[pos].1 > 1 {
                stack[pos].1 -= 1;
            } else {
                stack.remove(pos);
            }
        }
    };
    match kind {
        GateKind::Command => COMMAND_GATE_STACK.with(leave),
        GateKind::Scan => SCAN_GATE_STACK.with(leave),
    }
}

fn in_stack(kind: GateKind, key: usize) -> bool {
    let check = |stack: &RefCell<Vec<(usize, usize)>>| {
        stack.borrow().iter().any(|(k, d)| *k == key && *d > 0)
    };
    match kind {
        GateKind::Command => COMMAND_GATE_STACK.with(check),
        GateKind::Scan => SCAN_GATE_STACK.with(check),
    }
}

pub(crate) struct CommandGateGuard<'a> {
    lifetime: &'a SeamLifetime,
    shared: &'a Arc<Shared>,
    lock: Option<RwLockReadGuard<'a, ()>>,
    tracked_active: bool,
}

impl Drop for CommandGateGuard<'_> {
    fn drop(&mut self) {
        leave_stack(GateKind::Command, self.lifetime.key);
        drop(self.lock.take());
        if self.tracked_active {
            self.lifetime.release_active(self.shared, GateKind::Command);
        }
    }
}

pub(crate) struct ScanGateGuard<'a> {
    lifetime: &'a SeamLifetime,
    shared: &'a Arc<Shared>,
    lock: Option<MutexGuard<'a, ()>>,
    tracked_active: bool,
}

impl Drop for ScanGateGuard<'_> {
    fn drop(&mut self) {
        leave_stack(GateKind::Scan, self.lifetime.key);
        drop(self.lock.take());
        if self.tracked_active {
            self.lifetime.release_active(self.shared, GateKind::Scan);
        }
    }
}

/// Owns the process lease, command/scan gates, and teardown ordering for one Android backend.
pub(crate) struct SeamLifetime {
    key: usize,
    lease_release: Mutex<LeaseReleaseState>,
    lease_released_cv: Condvar,
    /// Serializes `dispose()` / `Drop` first-pass state teardown independently from `scan_gate`
    /// so a re-entrant watchdog disposal can never silently no-op behind an unrelated active scan.
    /// Never held across blocking worker/gate drains or condvar waits.
    dispose_gate: Mutex<()>,
    /// Serializes scan start and stop *across* their framework calls (never held with the state
    /// lock, never taken by a framework callback), so a stop cannot run between a start's
    /// registration and its framework call and leave a platform scan with no session to own it.
    scan_gate: Mutex<()>,
    /// Read-locked across non-scan unlocked JNI commands (`connect`, `disconnect`, GATT I/O,
    /// discovery, cache refresh, bond, cancel) and write-locked by `dispose()` before the final
    /// native sweep and `ProcessLease` release, so no stale command from a disposed backend can
    /// execute JNI against a successor backend's radio state.
    pub(crate) command_gate: RwLock<()>,
}

impl SeamLifetime {
    pub(crate) fn new(lease: Option<ProcessLease>) -> Self {
        Self {
            key: NEXT_INSTANCE_KEY.fetch_add(1, Ordering::Relaxed),
            lease_release: Mutex::new(LeaseReleaseState::new(lease)),
            lease_released_cv: Condvar::new(),
            dispose_gate: Mutex::new(()),
            scan_gate: Mutex::new(()),
            command_gate: RwLock::new(()),
        }
    }

    pub(crate) fn command_guard<'a>(&'a self, shared: &'a Arc<Shared>) -> CommandGateGuard<'a> {
        let key = self.key;
        if try_enter_nested(GateKind::Command, key) {
            return CommandGateGuard {
                lifetime: self,
                shared,
                lock: None,
                tracked_active: false,
            };
        }
        // Increment active_commands BEFORE acquiring `command_gate.read()` and before checking
        // `state.disposed`, so a concurrent re-entrant `dispose()` that skips
        // `command_gate.write()` can never observe `active_commands == 0` while this caller still
        // sees `state.disposed == false`.
        {
            let mut gate = self
                .lease_release
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            gate.active_commands += 1;
        }
        let lock = self
            .command_gate
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        push_fresh(GateKind::Command, key);
        CommandGateGuard {
            lifetime: self,
            shared,
            lock: Some(lock),
            tracked_active: true,
        }
    }

    pub(crate) fn scan_guard<'a>(&'a self, shared: &'a Arc<Shared>) -> ScanGateGuard<'a> {
        let key = self.key;
        if try_enter_nested(GateKind::Scan, key) {
            return ScanGateGuard {
                lifetime: self,
                shared,
                lock: None,
                tracked_active: false,
            };
        }
        {
            let mut gate = self
                .lease_release
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            gate.active_scans += 1;
        }
        let lock = self
            .scan_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        push_fresh(GateKind::Scan, key);
        ScanGateGuard {
            lifetime: self,
            shared,
            lock: Some(lock),
            tracked_active: true,
        }
    }

    pub(crate) fn in_command_gate(&self) -> bool {
        in_stack(GateKind::Command, self.key)
    }

    pub(crate) fn in_scan_gate(&self) -> bool {
        in_stack(GateKind::Scan, self.key)
    }

    fn release_active(&self, shared: &Arc<Shared>, kind: GateKind) {
        let deferred = {
            let mut gate = self
                .lease_release
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match kind {
                GateKind::Command => gate.active_commands = gate.active_commands.saturating_sub(1),
                GateKind::Scan => gate.active_scans = gate.active_scans.saturating_sub(1),
            }
            if gate.active_commands == 0 && gate.active_scans == 0 {
                let lease = if gate.disposal_complete {
                    gate.lease.take()
                } else {
                    None
                };
                if lease.is_some() {
                    gate.deferred_sweep_in_progress = true;
                } else {
                    self.lease_released_cv.notify_all();
                }
                lease
            } else {
                None
            }
        };
        if let Some(lease) = deferred {
            let _guard = DeferredSweepGuard { lifetime: self };
            finish_deferred_lease_release(shared, lease);
        }
    }

    pub(crate) fn dispose(
        &self,
        shared: &Arc<Shared>,
        timers: &TimerService,
    ) -> Result<(), BackendError> {
        let in_scan_gate = self.in_scan_gate();
        let in_command_gate = self.in_command_gate();
        let reentrant_worker = timers.is_current_thread() || jni_bridge::in_gatt_callback_thread();
        let is_reentrant = in_scan_gate || in_command_gate || reentrant_worker;
        // Phase A: Serialize state retirement and first-pass handle release under `dispose_gate`,
        // then drop `dispose_gate` BEFORE any blocking worker joins, gate locks, or condvar waits
        // so re-entrant callers can never AB-BA deadlock against non-reentrant drains.
        {
            let _dispose = if is_reentrant {
                match self.dispose_gate.try_lock() {
                    Ok(guard) => guard,
                    Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
                    Err(std::sync::TryLockError::WouldBlock) => return Ok(()),
                }
            } else {
                self.dispose_gate
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
            };
            // Take the disposal inventory and release the state lock before any JNI call:
            // every native sweep runs outside `Shared<State>` so a synchronous framework
            // callback can never re-enter the non-reentrant state mutex.
            let cleanup = shared.lock().take_disposal();
            if let Some(cleanup) = cleanup {
                jni_bridge::unregister_backend(shared);
                for client in cleanup.clients {
                    jni_bridge::release_client(client);
                }
                if let Err(error) = jni_bridge::sync_adapter_watch(shared) {
                    tracing::warn!(
                        target: "bleng_backend_android::adapter",
                        detail = ?error,
                        "cannot release the adapter-state receiver"
                    );
                }
                for (address, token) in cleanup.bond_pins {
                    jni_bridge::clear_pending_pin(&address, token);
                }
                if let Err(error) = jni_bridge::sync_bond_watch(shared) {
                    tracing::warn!(
                        target: "bleng_backend_android::bond",
                        detail = ?error,
                        "cannot release the bond-state receiver"
                    );
                }
                if let Some(client) = cleanup.scan_client {
                    let _ = jni_bridge::stop_scan(client);
                }
                jni_bridge::close_all_gatts();
                jni_bridge::stop_any_scan();
            }
        }
        // Phase B: Always run idempotent worker joins and gate barriers on every call (including
        // repeat `dispose()` after an earlier re-entrant `dispose()` skipped draining itself).
        // Never invoke process-wide `stop_any_scan()` / `close_all_gatts()` here: once
        // `ProcessLease` has been released, a successor `AndroidBackend` may already own those
        // static Java slots. Final native sweeps execute strictly while holding `ProcessLease`
        // in Phase A or under the single Phase C / deferred `lease` owner.
        timers.shutdown();
        if !jni_bridge::in_gatt_callback_thread() {
            jni_bridge::drain_gatt_callbacks();
        }
        if !in_scan_gate {
            let _scan = self
                .scan_gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        if !in_command_gate && !reentrant_worker {
            let _commands = self
                .command_gate
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        // Phase C: Mark disposal complete and settle `ProcessLease`. Re-entrant workers
        // (`bleng-watchdogs` / `bleng-android-gatt-cb`) cannot join/drain themselves and leave
        // `ProcessLease` held until a non-reentrant `dispose()` or `Drop` drains all workers.
        // Non-reentrant callers wait until every in-flight command/scan guard and any deferred
        // sweep have completed so `dispose() -> Ok(())` strictly guarantees the lease is released.
        if !reentrant_worker {
            let immediate_lease = {
                let mut gate = self
                    .lease_release
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                gate.disposal_complete = true;
                if !is_reentrant {
                    while gate.active_commands > 0
                        || gate.active_scans > 0
                        || gate.deferred_sweep_in_progress
                    {
                        gate = self
                            .lease_released_cv
                            .wait(gate)
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                    }
                }
                if gate.active_commands == 0 && gate.active_scans == 0 {
                    if let Some(lease) = gate.lease.take() {
                        gate.deferred_sweep_in_progress = true;
                        Some(lease)
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(lease) = immediate_lease {
                let _guard = DeferredSweepGuard { lifetime: self };
                finish_deferred_lease_release(shared, lease);
            }
        }
        Ok(())
    }
}

fn finish_deferred_lease_release(shared: &Arc<Shared>, mut lease: ProcessLease) {
    jni_bridge::close_all_gatts();
    jni_bridge::stop_any_scan();
    let _ = jni_bridge::sync_adapter_watch(shared);
    let _ = jni_bridge::sync_bond_watch(shared);
    if !jni_bridge::in_gatt_callback_thread() {
        jni_bridge::drain_gatt_callbacks();
    }
    lease.release();
}
