//! One BLE owner per app. Commands clone handles under short locks and wait outside them.
//! Retirement stops admission and drains the lane tables. Reopen retains the resource scope
//! and monotonic ids, but installs a fresh owner and an independent shutdown receipt.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use bleng::Bleng;
use bleng::lanes::{
    BondProgressDelivery, CompanionPresenceDelivery, ConnectionLane, NotificationDelivery,
    ScanDelivery,
};
use bleng_core::{
    AdapterSnapshot, BackendCapabilities, ConnectionId, NotificationMode, ScanSessionId,
};
use tauri::{AppHandle, Runtime};
use tokio::sync::{Mutex as AsyncMutex, MutexGuard as AsyncMutexGuard, Notify, futures::Notified};

use crate::error::{CommandResult, Failure, FailureExt};
use crate::pending::{GenericCompletion, Submitted, SubscriptionTarget};
use crate::views::{ConnectionEndedView, ShutdownView, SubscriptionView};

mod adapter;
mod links;
mod scan;
mod submissions;
mod subscriptions;

use adapter::AdapterWatch;
use links::LinkRegistry;
use scan::ScanLane;
pub(crate) use scan::ScanTimer;
pub(crate) use submissions::SubmissionReservation;
use submissions::SubmissionTable;
pub(crate) use subscriptions::SubscriptionEntry;

/// Remove handles under the individual table locks, then detach outside the owner lock.
struct DrainedLanes {
    submissions: Vec<Submitted>,
    subscriptions: Vec<SubscriptionEntry>,
    presence: Option<Arc<CompanionPresenceDelivery>>,
    scan: Option<Arc<ScanLane>>,
}

impl DrainedLanes {
    fn detach(self) {
        for submitted in self.submissions {
            submissions::detach_submitted(&submitted);
        }
        for entry in self.subscriptions {
            entry.delivery.detach();
        }
        if let Some(presence) = self.presence {
            presence.detach();
        }
        if let Some(scan) = self.scan {
            scan.abort_timer();
            scan.delivery.detach();
        }
    }

    /// Clears scan timers and drops bookkeeping references during owner shutdown WITHOUT detaching
    /// observation deliveries, so `Bleng::shutdown()` revokes every open lane with `OwnerRetired`
    /// (`bleng.closed`) instead of misreporting `Detached`.
    fn abort_timers(self) {
        if let Some(scan) = self.scan {
            scan.abort_timer();
        }
    }
}
#[derive(Default)]
struct CompanionSlot {
    // Keep the generation even when the lane is detached or the owner is reopened.
    id: u64,
    lane: Option<Arc<CompanionPresenceDelivery>>,
}

pub(super) struct BondLaneEntry {
    pub(super) lane: Arc<BondProgressDelivery>,
    pub(super) owner_webview: Option<String>,
}

/// The app's single BLE owner and everything a window holds against it.
pub(crate) struct HostState {
    owner: StdMutex<OwnerSlot>,
    reopen_config: Option<(bleng::provider::BackendChoice, bleng::ResourceScope)>,
    capabilities: BackendCapabilities,
    /// Admission checks run under individual lane locks without taking the owner lock.
    retired: AtomicBool,
    /// Monotonic generation bumped on retirement and reopen so detached background tasks
    /// (`install_link`, `watch_adapter`) from a retired owner cannot clobber a reopened owner.
    owner_generation: AtomicU64,
    /// Serializes replacement and remembers any unverified cleanup independently of
    /// the last installed owner's shutdown receipt. Dropping a future releases only the lock.
    reopen_lock: AsyncMutex<Option<String>>,
    /// Every submission no `wait_*` has consumed yet, by the id the window was given. Released when
    /// the owner retires, so a window's bookkeeping cannot outlive the owner it describes.
    submissions: StdMutex<SubmissionTable>,
    /// Bond progress lanes, which outlive `wait_operation`: a window may read the receipt first and
    /// still pull interim states afterwards (or the other way round). Released on retirement for the
    /// same reason as `submissions`.
    bond_lanes: StdMutex<HashMap<u64, BondLaneEntry>>,
    /// The one companion-presence lane this window opened, if any.
    companion_presence: StdMutex<CompanionSlot>,
    /// The newest adapter snapshot this window observed, and the version that identifies it.
    pub(crate) adapter: AdapterWatch,
    next_operation: AtomicU64,
    next_draining_seq: AtomicU64,
    scan: StdMutex<Option<Arc<ScanLane>>>,
    /// Every link this window still knows about, and the waiter a `connection_end` pulls on.
    pub(crate) links: LinkRegistry,
    subscriptions: StdMutex<HashMap<u64, SubscriptionEntry>>,
    /// Asks the platform for the OS runtime permission a radio operation needs, if this host has
    /// such a gate at all.
    ///
    /// It is a closure, not a platform branch: setup installs the one this host can offer (Android
    /// raises its dialog; every other platform has nothing to ask) and the submission path calls it,
    /// so no command can forget the ask. It never blocks — the answer is observed by the backend,
    /// not awaited here.
    permission_ask: Arc<dyn Fn() + Send + Sync>,
}

struct OwnerSlot {
    live: Option<Arc<Bleng>>,
    retirement: Arc<Retirement>,
}

impl OwnerSlot {
    fn new(owner: Arc<Bleng>) -> Self {
        Self {
            live: Some(owner),
            retirement: Arc::default(),
        }
    }
}

/// Each retiring generation keeps its own receipt, even after a successor is installed.
#[derive(Default)]
pub(crate) struct Retirement {
    outcome: StdMutex<Option<Result<ShutdownView, Failure>>>,
    done: Notify,
}

impl Retirement {
    /// Records the first shutdown outcome (success or failure) and wakes any concurrent callers.
    fn record(&self, outcome: Result<ShutdownView, Failure>) {
        *lock(&self.outcome) = Some(outcome);
        self.done.notify_waiters();
    }

    /// Waits for the first retirement's outcome, never returning a synthetic empty map.
    async fn wait_outcome(&self) -> Result<ShutdownView, Failure> {
        loop {
            let notice = self.done.notified();
            tokio::pin!(notice);
            notice.as_mut().enable();
            if let Some(outcome) = lock(&self.outcome).clone() {
                return outcome;
            }
            notice.await;
        }
    }
}

impl HostState {
    pub(crate) fn new(bleng: Arc<Bleng>, capabilities: BackendCapabilities) -> Self {
        let adapter = AdapterWatch::default();
        adapter.track(&bleng.adapter_snapshot());
        Self {
            owner: StdMutex::new(OwnerSlot::new(bleng)),
            reopen_config: None,
            capabilities,
            retired: AtomicBool::new(false),
            owner_generation: AtomicU64::new(1),
            reopen_lock: AsyncMutex::new(None),
            submissions: StdMutex::new(SubmissionTable::default()),
            bond_lanes: StdMutex::new(HashMap::new()),
            companion_presence: StdMutex::default(),
            adapter,
            next_operation: AtomicU64::new(1),
            next_draining_seq: AtomicU64::new(1),
            scan: StdMutex::new(None),
            links: LinkRegistry::default(),
            subscriptions: StdMutex::new(HashMap::new()),
            permission_ask: Arc::new(|| {}),
        }
    }

    pub(crate) async fn lock_reopen(&self) -> Result<AsyncMutexGuard<'_, Option<String>>, String> {
        let guard = self.reopen_lock.lock().await;
        if let Some(reason) = guard.as_ref() {
            return Err(reason.clone());
        }
        Ok(guard)
    }

    /// Installs how this host asks for its radio permission.
    ///
    /// The default is "nothing to ask", which is what every test and every non-Android platform
    /// wants; the Android plugin setup replaces it with the real dialog request.
    pub(crate) fn with_permission_ask(mut self, ask: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.permission_ask = ask;
        self
    }

    pub(crate) fn with_choice(
        mut self,
        choice: bleng::provider::BackendChoice,
        scope: bleng::ResourceScope,
    ) -> Self {
        self.reopen_config = Some((choice, scope));
        self
    }

    pub(crate) fn reopen_config(
        &self,
    ) -> Option<&(bleng::provider::BackendChoice, bleng::ResourceScope)> {
        self.reopen_config.as_ref()
    }

    /// Replaces a cleanly retired owner with a freshly assembled one so a batched test session
    /// can run sequential independent owners inside one app process after resource-zero cleanup.
    /// Returns the new monotonic owner generation for tasks bound to the reopened owner.
    pub(crate) fn install_reopened(&self, bleng: Arc<Bleng>) -> Result<u64, String> {
        if !self.is_retired() {
            return Err("cannot reopen while the previous BLE owner is still live".to_owned());
        }
        let mut owner_guard = lock(&self.owner);
        if owner_guard.live.is_some() {
            return Err("cannot reopen while the previous BLE owner is still held".to_owned());
        }
        // Advance generation before clearing or seeding reopened state so any detached task from
        // the prior owner sees the mismatch under the same locks before it can mutate anything.
        let generation = self.owner_generation.fetch_add(1, Ordering::AcqRel) + 1;
        let old = self.drain_lanes();
        self.links.clear();
        self.adapter.track(&bleng.adapter_snapshot());
        *owner_guard = OwnerSlot::new(bleng);
        self.retired.store(false, Ordering::Release);
        drop(owner_guard);
        old.detach();
        Ok(generation)
    }

    pub(crate) fn owner_generation(&self) -> u64 {
        self.owner_generation.load(Ordering::Acquire)
    }

    pub(crate) fn track_adapter_for_generation(
        &self,
        generation: u64,
        snapshot: &AdapterSnapshot,
    ) -> bool {
        self.adapter
            .track_if_generation(&self.owner_generation, generation, snapshot)
    }

    /// Whether the platform needs the OS runtime permission before a radio operation.
    ///
    /// Called from the submission path, never from plugin setup: installing the plugin does not
    /// raise a dialog, only asking for a BLE capability does.
    pub(crate) fn ask_permission(&self) {
        (self.permission_ask)();
    }

    pub(crate) fn capabilities(&self) -> &BackendCapabilities {
        &self.capabilities
    }

    /// Clones the live owner out without holding a lock across `.await`.
    pub(crate) fn owner(&self) -> CommandResult<Arc<Bleng>> {
        self.owner_with_generation().map(|(_, owner)| owner)
    }

    /// Atomically reads the live owner and its matching monotonic generation under the owner lock.
    pub(crate) fn owner_with_generation(&self) -> CommandResult<(u64, Arc<Bleng>)> {
        if self.is_retired() {
            return Err(Failure::shutting_down());
        }
        let slot = lock(&self.owner);
        let generation = self.owner_generation.load(Ordering::Acquire);
        let owner = slot.live.clone().ok_or_else(Failure::shutting_down)?;
        Ok((generation, owner))
    }

    /// Takes the owner out for shutdown. Later commands refuse instead of resurrecting it.
    pub(crate) fn take_owner(&self) -> (Option<Arc<Bleng>>, Arc<Retirement>) {
        let (taken, retirement) = {
            let mut slot = lock(&self.owner);
            let retirement = Arc::clone(&slot.retirement);
            let Some(owner) = slot.live.take() else {
                return (None, retirement);
            };
            self.retired.store(true, Ordering::Release);
            self.owner_generation.fetch_add(1, Ordering::AcqRel);
            (owner, retirement)
        };
        // Wake parked adapter and connection_end pulls so they observe retirement immediately.
        self.adapter.wake();
        self.links.wake();
        self.drain_lanes().abort_timers();
        (Some(taken), retirement)
    }

    fn drain_lanes(&self) -> DrainedLanes {
        lock(&self.bond_lanes).clear();
        let submissions = lock(&self.submissions).drain();
        let subscriptions = lock(&self.subscriptions)
            .drain()
            .map(|(_, entry)| entry)
            .collect();
        let presence = lock(&self.companion_presence).lane.take();
        let scan = lock(&self.scan).take();
        DrainedLanes {
            submissions,
            subscriptions,
            presence,
            scan,
        }
    }

    /// Whether the owner was taken for shutdown.
    pub(crate) fn is_retired(&self) -> bool {
        self.retired.load(Ordering::Acquire)
    }

    /// Takes the owner and returns what retiring it released.
    ///
    /// Cancel-safe: `owner.shutdown()` is driven inside a detached task with a drop guard so
    /// cancelling one caller's IPC future (for example a closing webview) never aborts teardown or
    /// strands `RunEvent::Exit`'s `wait_outcome().await`.
    pub(crate) async fn retire(self: &Arc<Self>) -> Result<ShutdownView, Failure> {
        let (owner, retirement) = self.take_owner();
        if let Some(owner) = owner {
            struct RecordOnPanic {
                receipt: Arc<Retirement>,
                recorded: bool,
            }
            impl Drop for RecordOnPanic {
                fn drop(&mut self) {
                    if !self.recorded {
                        self.receipt
                            .record(Err(Failure::host(bleng::BlengError::WorkerStopped)));
                    }
                }
            }
            let mut guard = RecordOnPanic {
                receipt: Arc::clone(&retirement),
                recorded: false,
            };
            tauri::async_runtime::spawn(async move {
                let outcome = owner.shutdown().await.map_err(Failure::host);
                guard.receipt.record(outcome);
                guard.recorded = true;
                drop(guard);
            });
        }
        retirement.wait_outcome().await
    }

    pub(crate) fn set_companion_presence(
        &self,
        generation: u64,
        lane: Arc<CompanionPresenceDelivery>,
    ) -> CommandResult<u64> {
        let (id, previous) = {
            let mut slot = lock(&self.companion_presence);
            if self.is_retired() || generation != self.owner_generation() {
                drop(slot);
                lane.detach();
                return Err(Failure::shutting_down());
            }
            slot.id += 1;
            (slot.id, slot.lane.replace(lane))
        };
        if let Some(previous) = previous {
            previous.detach();
        }
        Ok(id)
    }

    pub(crate) fn companion_presence_lane(
        &self,
        expected: Option<u64>,
    ) -> Option<Arc<CompanionPresenceDelivery>> {
        let slot = lock(&self.companion_presence);
        if expected.is_some_and(|id| id != slot.id) {
            return None;
        }
        slot.lane.clone()
    }

    pub(crate) fn detach_companion_presence(&self, expected: Option<u64>) {
        let lane = {
            let mut slot = lock(&self.companion_presence);
            if expected.is_some_and(|id| id != slot.id) {
                return;
            }
            slot.lane.take()
        };
        if let Some(lane) = lane {
            lane.detach();
        }
    }

    /// Retires the installed companion-presence lane only if it is still `expected`.
    pub(crate) fn retire_companion_presence_if(&self, expected: &Arc<CompanionPresenceDelivery>) {
        let taken = {
            let mut guard = lock(&self.companion_presence);
            if guard
                .lane
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, expected))
            {
                guard.lane.take()
            } else {
                None
            }
        };
        if let Some(lane) = taken {
            lane.detach();
        }
    }
}
/// A poisoned bookkeeping lock is a bug, not a reason to fail a command: the data it guards is a
/// plain map of handles, and refusing every later command would be worse than continuing.
fn lock<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The one owner's state, as a Rust entry point reaches it when managed.
pub(crate) fn try_shared<R: Runtime>(app: &AppHandle<R>) -> Option<Arc<HostState>> {
    use tauri::Manager as _;
    app.try_state::<Arc<HostState>>()
        .map(|state| Arc::clone(state.inner()))
}
