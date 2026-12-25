//! CoreBluetooth `CBCentralManager` lifecycle, process lease ownership, and replacement recovery.

use std::cell::Cell;
use std::sync::{Arc, Mutex};

use bleng_backend_kit::invalid_state;
use bleng_backend_kit::lease::ProcessLease;
use bleng_core::{BleEvent, CommandDispatchError, InitializeCommand};
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2_core_bluetooth::{
    CBCentralManager, CBCentralManagerOptionRestoreIdentifierKey,
    CBCentralManagerOptionShowPowerAlertKey, CBManager,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString};

use crate::delegate::Delegate;
use crate::mapper;
use crate::model::Recovery;
use crate::native::{NativeQueue, NativeRetained};
use crate::shared::Shared;

thread_local! {
    static IN_RECOVERY_THREAD: Cell<Option<usize>> = const { Cell::new(None) };
}

pub(crate) fn in_recovery_thread_for(controller: &Arc<Controller>) -> bool {
    let target = Arc::as_ptr(controller) as usize;
    IN_RECOVERY_THREAD.with(|current| current.get() == Some(target))
}

pub(crate) struct RecoveryThreadGuard(Option<usize>);

impl RecoveryThreadGuard {
    pub(crate) fn enter(controller: &Arc<Controller>) -> Self {
        let prev =
            IN_RECOVERY_THREAD.with(|slot| slot.replace(Some(Arc::as_ptr(controller) as usize)));
        Self(prev)
    }
}

impl Drop for RecoveryThreadGuard {
    fn drop(&mut self) {
        IN_RECOVERY_THREAD.with(|slot| slot.set(self.0));
    }
}

pub(crate) struct Controller {
    pub(crate) shared: Arc<Shared>,
    pub(crate) queue: NativeQueue,
    pub(crate) lease: Mutex<Option<ProcessLease>>,
    /// The iOS restore identity, when this process may request state restoration.
    pub(crate) restore_identifier: Option<String>,
    /// Tracked replacement worker so `dispose_inner` joins it before releasing `ProcessLease`.
    pub(crate) recovery_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

fn manager_options(
    restore_identifier: Option<&str>,
) -> Retained<NSDictionary<NSString, AnyObject>> {
    let show_power_key = unsafe { CBCentralManagerOptionShowPowerAlertKey };
    let show_power: Retained<AnyObject> = Retained::into_super(Retained::into_super(
        Retained::into_super(NSNumber::new_bool(false)),
    ));
    let Some(identifier) = restore_identifier else {
        return NSDictionary::from_retained_objects(&[show_power_key], &[show_power]);
    };
    // The option is what makes iOS hand a preserved central back after relaunching the app; the
    // delegate already keeps those peers native without claiming them (see `restore`).
    let restore_key = unsafe { CBCentralManagerOptionRestoreIdentifierKey };
    let restore: Retained<AnyObject> =
        Retained::into_super(Retained::into_super(NSString::from_str(identifier)));
    NSDictionary::from_retained_objects(&[show_power_key, restore_key], &[show_power, restore])
}

impl Controller {
    /// Wait for the old manager callback to return on `self.queue` before retiring its native
    /// objects, then run replacement off `self.queue` so iOS state-restoration
    /// `initWithDelegate:queue:options:` can never self-deadlock on `self.queue`.
    pub(crate) fn schedule_replacement(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        self.queue.0.exec_async(move || {
            let Some(controller) = weak.upgrade() else {
                return;
            };
            let _queue_guard = crate::delegate::DelegateQueueGuard::enter(&controller);
            // Do not spawn a fresh recovery thread once disposal has begun.
            if controller.shared.act(|state, _| state.disposed) {
                return;
            }
            let previous = controller
                .recovery_thread
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            let weak_worker = Arc::downgrade(&controller);
            let run = move || {
                // Join any earlier recovery worker off `self.queue` so a chained recovery can
                // never deadlock `self.queue` against `willRestoreState:` or `dispose_inner()`.
                if let Some(prev) = previous {
                    let _ = prev.join();
                }
                let Some(controller) = weak_worker.upgrade() else {
                    return;
                };
                let _recovery_guard = RecoveryThreadGuard::enter(&controller);
                objc2::rc::autoreleasepool(|_| {
                    if let Err(payload) =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            controller.replace_if_needed();
                        }))
                    {
                        std::mem::forget(payload);
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            controller.shared.act(|state, events| {
                                crate::watchdog::fail_closed_after_panic(
                                    state,
                                    "manager replacement",
                                    None,
                                    events,
                                );
                            });
                        }));
                    }
                });
            };
            match std::thread::Builder::new()
                .name("bleng-apple-recovery".to_owned())
                .spawn(run)
            {
                Ok(handle) => {
                    *controller
                        .recovery_thread
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(handle);
                }
                Err(_) => {
                    // `previous` was moved into `run` and dropped on spawn failure (detaching it),
                    // which is safe since no new thread holds a lease; fall back to reporting the
                    // current adapter state so `Recovery::Queued` does not wedge.
                    let invalidated = controller.shared.act(|state, events| {
                        if !state.disposed && state.recovery == Recovery::Queued {
                            if let Some(manager) = state.manager.as_ref() {
                                let code = unsafe { manager.as_ref().state() };
                                let auth = unsafe { CBManager::authorization_class() };
                                return crate::connection::handle_adapter_state_change(
                                    state, code, auth, events,
                                );
                            }
                            state.recovery = Recovery::Idle;
                        }
                        Vec::new()
                    });
                    drop(invalidated);
                }
            }
        });
    }

    pub(crate) fn join_recovery_thread(&self) {
        let handle = self
            .recovery_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }

    pub(crate) fn replace_if_needed(self: &Arc<Self>) {
        let Ok(lease) = self.lease_guard() else {
            return;
        };
        let mut lease = Some(lease);
        // Atomically check recovery state and enqueue any state-change events under one state
        // lock, deferring `on_event` delivery until after `self.controller.lease` is dropped so
        // no `didUpdateState:` can interleave and no sink callback can deadlock on `lease`.
        let mut released = Vec::new();
        let (retired, drain) = self.shared.act_deferred(|state, events| {
            if state.disposed || state.recovery != Recovery::Queued {
                return None;
            }
            let manager = state.manager.as_ref()?;
            let code = unsafe { manager.as_ref().state() };
            let auth = unsafe { CBManager::authorization_class() };
            // A late terminal or a new loss may have arrived before this recovery turn.
            if !state.queue_recovery(code, auth) {
                released =
                    crate::connection::handle_adapter_state_change(state, code, auth, events);
                return None;
            }
            let manager = state.manager.take()?;
            unsafe { manager.as_ref().setDelegate(None) };
            state.recovery = Recovery::AwaitingState;
            state.initializing = true;
            Some((manager, state.delegate.take()))
        });
        let Some((old, delegate)) = retired else {
            drop(released);
            drop(lease.take());
            drain.flush();
            return;
        };
        // Swap path emitted no events, so `drain` is unarmed and drops as a no-op.
        drop(drain);
        // Never register an iOS restoration identifier twice. If CoreBluetooth
        // still retains the old manager, keep the original quarantine and peripheral cache intact.
        let previous = objc2::rc::Weak::from_retained(&old.0);
        drop(old);
        if let Some(manager) = previous.load() {
            let mut manager = Some(manager);
            let mut delegate = delegate;
            let (invalidated, rollback_drain) = self.shared.act_deferred(|state, events| {
                if state.disposed {
                    return Vec::new();
                }
                state.initializing = false;
                state.delegate = delegate.take();
                let restored_manager = manager.take().expect("checked above");
                unsafe {
                    restored_manager.setDelegate(
                        state
                            .delegate
                            .as_ref()
                            .map(|d| ProtocolObject::from_ref(d.as_ref())),
                    )
                };
                let code = unsafe { restored_manager.state() };
                let auth = unsafe { CBManager::authorization_class() };
                state.manager = Some(NativeRetained(restored_manager));
                // We kept the old manager rather than installing a replacement, so restore
                // `Recovery::Queued` before folding its state: leaving `Recovery::AwaitingState`
                // would suppress `was_known` and `recovering` checks on rollback.
                state.recovery = Recovery::Queued;
                crate::connection::handle_adapter_state_change(state, code, auth, events)
            });
            // Drop any retained ObjC handles BEFORE releasing `self.controller.lease` so no
            // concurrent disposal can drop `ProcessLease` while an old `CBCentralManager` lives.
            drop(delegate);
            drop(manager);
            drop(invalidated);
            drop(lease.take());
            rollback_drain.flush();
            return;
        }
        drop(delegate);
        let invalidated = self.shared.lock().clear_invalidated_peripherals();
        drop(invalidated);
        if let Some(lease) = lease
            && let Err(error) = self.install(lease)
        {
            tracing::debug!(?error, "Apple manager replacement interrupted");
        }
    }

    pub(crate) fn initialize(
        self: &Arc<Self>,
        command: InitializeCommand,
    ) -> Result<(), CommandDispatchError> {
        let lease = self.lease_guard()?;
        {
            let mut state = self.shared.lock();
            if state.disposed {
                return Err(CommandDispatchError::Closed);
            }
            if state.ingress.is_none() {
                return Err(invalid_state(
                    "the Apple backend event ingress is not bound",
                ));
            }
            if state.manager.is_some()
                || state.init_command.is_some()
                || state.initializing
                || state.recovery != Recovery::Idle
            {
                return Err(invalid_state("the Apple backend is already initialized"));
            }
            state.initializing = true;
            state.init_command = Some(command.command_id);
        }
        self.install(lease)
    }

    // Disposal waits outside the state lock for construction to finish. Release
    // before delivering events so a sink can request shutdown without deadlock.
    fn lease_guard(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Option<ProcessLease>>, CommandDispatchError> {
        let guard = self.lease.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            return Err(CommandDispatchError::Closed);
        }
        Ok(guard)
    }

    fn install(
        self: &Arc<Self>,
        lease: std::sync::MutexGuard<'_, Option<ProcessLease>>,
    ) -> Result<(), CommandDispatchError> {
        struct InitGuard<'a> {
            shared: &'a Shared,
            active: bool,
        }
        impl Drop for InitGuard<'_> {
            fn drop(&mut self) {
                if self.active {
                    let old_delegate = self.shared.act(|state, events| {
                        state.initializing = false;
                        state.init_command = None;
                        state.deferred_init_state = None;
                        if state.recovery == Recovery::AwaitingState {
                            state.recovery = Recovery::Idle;
                            state.recovery_watchdog.disarm(state.timers.as_ref(), 0);
                            if !state.disposed {
                                events.push(BleEvent::BackendError {
                                    error: mapper::internal_error(
                                        "the replacement CoreBluetooth manager failed to initialize",
                                    ),
                                });
                            }
                        }
                        state.delegate.take()
                    });
                    drop(old_delegate);
                }
            }
        }
        let mut init_guard = InitGuard {
            shared: &self.shared,
            active: true,
        };
        // Move `lease` AFTER declaring `init_guard` so that on any unwind before `lease.take()`,
        // Rust drops `lease` (releasing `self.controller.lease`) BEFORE `InitGuard::drop` runs
        // and synchronously delivers `BleEvent::BackendError` to the event sink.
        let mut lease = Some(lease);
        let delegate = NativeRetained(Delegate::new(Arc::downgrade(self)));
        {
            let mut state = self.shared.lock();
            if state.disposed {
                return Err(CommandDispatchError::Closed);
            }
            state.delegate = Some(delegate.clone());
        }
        // Create `CBCentralManager` outside the state mutex: on iOS background state restoration,
        // `initWithDelegate:queue:options:` can synchronously invoke `centralManager:willRestoreState:`
        // on our delegate queue before returning, which acquires the same state mutex.
        let options = manager_options(self.restore_identifier.as_deref());
        let manager = unsafe {
            CBCentralManager::initWithDelegate_queue_options(
                CBCentralManager::alloc(),
                Some(ProtocolObject::from_ref(delegate.as_ref())),
                Some(&*self.queue.0),
                Some(&*options),
            )
        };
        let mut released = Vec::new();
        let (discarded, drain) = self.shared.act_deferred(|state, events| {
            state.initializing = false;
            init_guard.active = false;
            if state.disposed {
                state.deferred_init_state = None;
                unsafe { manager.setDelegate(None) };
                return Some(manager);
            }
            state.manager = Some(NativeRetained(manager));
            if state.recovery == Recovery::AwaitingState {
                state.manager_replaced();
            }
            if let Some((code, authorization)) = state.deferred_init_state.take() {
                released = crate::connection::handle_adapter_state_change(
                    state,
                    code,
                    authorization,
                    events,
                );
                if crate::connection::take_restored_scan_stop(state, code)
                    && let Some(manager) = state.manager.as_ref()
                {
                    unsafe { manager.as_ref().stopScan() };
                }
            }
            None
        });
        let was_disposed = discarded.is_some();
        // Drop any discarded `CBCentralManager` BEFORE releasing `self.controller.lease` so
        // disposal cannot release `ProcessLease` while this instance is still alive, then release
        // `lease` BEFORE flushing deferred events to `on_event`.
        drop(discarded);
        drop(released);
        drop(lease.take());
        drain.flush();
        if was_disposed {
            Err(CommandDispatchError::Closed)
        } else {
            Ok(())
        }
    }
}
