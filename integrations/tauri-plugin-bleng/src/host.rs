//! One owner per app, plus the few handles a window needs to `wait`/`cancel`/`next`.
//!
//! This is the adapter's own bookkeeping, not a session: there is no lease, no reattach and no
//! carrier. The owner mutex serialises commands so two invokes cannot interleave inside it. A window
//! keeps five things, each with one owner here:
//!
//! - the **submissions** no `wait_*` has consumed yet (`submissions`, plus `bond_lanes` for a
//!   progress lane that outlives its receipt);
//! - the **scan** lane and the **subscription** lanes, because a lane is installed with the answer
//!   that created it;
//! - the **adapter** snapshot with its version ([`AdapterWatch`]): a state, not a stream;
//! - the **links** it knows and their retained ends ([`LinkRegistry`]): the end and the wake-up are
//!   one call, so no pull can observe "not live and no end".
//!
//! Two shapes carry their own lock and their own waiter; the plain maps do not, because their
//! invariant is a cross-map one that a command holds across (the owner mutex or a lane handle).
//!
//! The state is managed as an `Arc`, so a pump task can retire its own entry when a lane ends.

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

/// How many ended links a window can still read.
const MAX_RETAINED_ENDS: usize = 32;

/// Maximum unconsumed operation submissions retained per window.
const MAX_PENDING_SUBMISSIONS: usize = 256;

/// Age after which an unwaited, untouched submission may be pruned when the table is at capacity.
const ABANDONED_SUBMISSION_TTL: Duration = Duration::from_secs(300);

/// Maximum bond progress lanes retained per window.
const MAX_BOND_LANES: usize = 32;

/// Maximum disconnected subscriptions kept around for post-disconnect backlog draining.
const MAX_DRAINING_SUBSCRIPTIONS: usize = 64;

/// Longest a scan start (or the stop a bounded scan sends itself) may take.
const SCAN_START_TIMEOUT_MS: u64 = 10_000;

/// Bookkeeping for one unconsumed submission.
struct SubmissionSlot {
    submitted: Submitted,
    last_touched: Instant,
    active_waits: usize,
    wait_epoch: u64,
}

/// All pending submissions plus in-flight pre-submit reservations.
#[derive(Default)]
struct SubmissionTable {
    entries: HashMap<u64, SubmissionSlot>,
    reserved: usize,
}

impl SubmissionTable {
    fn total_slots(&self) -> usize {
        self.entries.len() + self.reserved
    }

    /// Removes ended unwaited `ScanStart` entries and untouched submissions older than `ttl`.
    /// Returns the removed submissions so the caller can detach their delivery lanes outside the lock.
    fn prune_locked(&mut self, ttl: Duration) -> Vec<Submitted> {
        let now = Instant::now();
        let mut stale_ids = Vec::new();
        for (&id, slot) in &self.entries {
            if slot.active_waits > 0 {
                continue;
            }
            let ended_scan = matches!(
                &slot.submitted,
                Submitted::ScanStart { delivery, .. }
                    if delivery.is_ended()
                        || (delivery.observed_scan_id().is_some() && !delivery.is_scanning())
            );
            let expired = now.saturating_duration_since(slot.last_touched) >= ttl;
            if ended_scan || expired {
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
    committed: bool,
}

impl SubmissionReservation<'_> {
    pub(crate) fn commit(mut self, submitted: Submitted) -> CommandResult<u64> {
        let retired = {
            let mut table = lock(&self.state.submissions);
            table.reserved = table.reserved.saturating_sub(1);
            self.committed = true;
            if self.state.is_retired() {
                true
            } else {
                let operation = self.state.next_operation();
                table.entries.insert(
                    operation,
                    SubmissionSlot {
                        submitted: submitted.clone(),
                        last_touched: Instant::now(),
                        active_waits: 0,
                        wait_epoch: 0,
                    },
                );
                return Ok(operation);
            }
        };
        if retired {
            detach_submitted(&submitted);
        }
        Err(Failure::shutting_down())
    }
}

impl Drop for SubmissionReservation<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let mut table = lock(&self.state.submissions);
            table.reserved = table.reserved.saturating_sub(1);
        }
    }
}

/// RAII marker tracking one active `wait_*` call on a submission slot.
///
/// Keeps the submission protected from idle pruning while awaited and lets `finish_submission`
/// distinguish a concurrent secondary wait seeing `bleng.operation_result_consumed` from an
/// already-consumed slot with no overlapping wait.
pub(crate) struct WaitGuard<'a> {
    state: &'a HostState,
    operation: u64,
    submitted: Submitted,
    had_concurrent_wait: bool,
    wait_epoch: u64,
    finished: bool,
}

impl WaitGuard<'_> {
    pub(crate) fn clone_submitted(&self) -> Submitted {
        self.submitted.clone()
    }
}

impl Drop for WaitGuard<'_> {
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

fn detach_submitted(submitted: &Submitted) {
    match submitted {
        Submitted::ScanStart { delivery, .. } => delivery.detach(),
        Submitted::EnableSubscription { delivery, .. } => delivery.detach(),
        Submitted::Plain(_)
        | Submitted::Connect { .. }
        | Submitted::StopScan { .. }
        | Submitted::DisableSubscription { .. } => {}
    }
}

/// The app's single BLE owner and everything a window holds against it.
pub(crate) struct HostState {
    /// The owner, shared concurrently via `Arc<Bleng>` (`None` after retirement).
    owner: StdMutex<Option<Arc<Bleng>>>,
    choice: Option<bleng::provider::BackendChoice>,
    capabilities: BackendCapabilities,
    /// Retirement, as one value: the flag that stops new work and the evidence a redundant shutdown
    /// repeats.
    retirement: Retirement,
    /// Monotonic generation bumped on retirement and reopen so detached background tasks
    /// (`install_link`, `watch_adapter`) from a retired owner cannot clobber a reopened owner.
    owner_generation: AtomicU64,
    /// Serialises `reopen` calls so concurrent reopens cannot assemble overlapping owners.
    reopen_lock: AsyncMutex<()>,
    /// Every submission no `wait_*` has consumed yet, by the id the window was given. Released when
    /// the owner retires, so a window's bookkeeping cannot outlive the owner it describes.
    submissions: StdMutex<SubmissionTable>,
    /// Bond progress lanes, which outlive `wait_operation`: a window may read the receipt first and
    /// still pull interim states afterwards (or the other way round). Released on retirement for the
    /// same reason as `submissions`.
    bond_lanes: StdMutex<HashMap<u64, Arc<BondProgressDelivery>>>,
    /// The one companion-presence lane this window opened, if any.
    companion_presence: StdMutex<Option<Arc<CompanionPresenceDelivery>>>,
    /// The newest adapter snapshot this window observed, and the version that identifies it.
    pub(crate) adapter: AdapterWatch,
    next_operation: AtomicU64,
    next_disconnected_seq: AtomicU64,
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

/// Whether the owner has been retired, and what the first retirement released.
///
/// Two facts, one concern. The flag is atomic because a parked pull and a command arriving after
/// shutdown both read it without the owner lock, and it is set *before* the owner is taken so that a
/// command arriving mid-shutdown refuses instead of waiting behind the shutdown. The evidence is
/// written once, by the call that actually took the owner, so a redundant shutdown repeats it instead
/// of answering an empty map (which cannot be told apart from "nothing to prove").
#[derive(Default)]
struct Retirement {
    retired: AtomicBool,
    outcome: StdMutex<Option<Result<ShutdownView, Failure>>>,
    done: Notify,
}

impl Retirement {
    /// Marks the owner as retiring. Called once, before the owner is taken.
    fn begin(&self) {
        self.retired.store(true, Ordering::Release);
    }

    fn is_retired(&self) -> bool {
        self.retired.load(Ordering::Acquire)
    }

    fn reset(&self) {
        *lock(&self.outcome) = None;
        self.retired.store(false, Ordering::Release);
    }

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

/// What this window knows about one link.
#[derive(Clone)]
enum LinkPhase {
    /// The link is live, so `status` lists it and `connection_end` waits for its end.
    Live,
    /// The end fact, retained so a window that subscribed late (a webview reload) still reads it.
    Ended(Box<ConnectionEndedView>),
}

/// Every known link, the bounded retention of their ends, and the waiter a pull parks on.
///
/// One map, one lock, one notify. Recording an end and waking the pulls that wait for it are the
/// same call, so two invariants hold by construction rather than by convention: no pull can observe
/// "not live and no end", and no end can be recorded without waking somebody.
#[derive(Default)]
pub(crate) struct LinkRegistry {
    links: StdMutex<LinkBook>,
    /// Outside the lock on purpose: a pull borrows a waiter from it *before* reading the state.
    changed: Notify,
}

#[derive(Default)]
struct LinkBook {
    links: HashMap<u64, LinkPhase>,
    /// Retention order of `Ended` entries only; the oldest end is dropped, never the newest.
    order: VecDeque<u64>,
}

impl LinkRegistry {
    /// Records a newly live link. `status` lists it from now on.
    pub(crate) fn track(&self, connection: u64) {
        lock(&self.links).links.insert(connection, LinkPhase::Live);
    }

    pub(crate) fn clear(&self) {
        let mut book = lock(&self.links);
        book.links.clear();
        book.order.clear();
    }

    /// Links `status` lists: live only, never an ended one.
    pub(crate) fn live(&self) -> Vec<u64> {
        let mut ids: Vec<u64> = lock(&self.links)
            .links
            .iter()
            .filter(|(_, phase)| matches!(phase, LinkPhase::Live))
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Records one link's end only if `current_gen` still matches `expected`, preventing a
    /// detached watcher from a retired owner from clobbering a reopened owner's link with the same id.
    pub(crate) fn record_end_if_generation(
        &self,
        current_gen: &AtomicU64,
        expected: u64,
        connection: u64,
        end: ConnectionEndedView,
    ) -> bool {
        let mut book = lock(&self.links);
        if current_gen.load(Ordering::Acquire) != expected {
            return false;
        }
        let first_end = !matches!(book.links.get(&connection), Some(LinkPhase::Ended(_)));
        book.links
            .insert(connection, LinkPhase::Ended(Box::new(end)));
        if first_end {
            book.order.push_back(connection);
        }
        while book.order.len() > MAX_RETAINED_ENDS {
            let Some(oldest) = book.order.pop_front() else {
                break;
            };
            book.links.remove(&oldest);
        }
        true
    }

    pub(crate) fn notify_waiters(&self) {
        self.changed.notify_waiters();
    }

    /// The retained end of one link, if this window can still read it.
    pub(crate) fn retained(&self, connection: u64) -> Option<ConnectionEndedView> {
        match lock(&self.links).links.get(&connection) {
            Some(LinkPhase::Ended(end)) => Some((**end).clone()),
            Some(LinkPhase::Live) | None => None,
        }
    }

    /// Whether this window may still hear about the link: live or ended-but-retained.
    pub(crate) fn knows(&self, connection: u64) -> bool {
        lock(&self.links).links.contains_key(&connection)
    }

    /// Whether the link is currently live (not ended and not evicted).
    pub(crate) fn is_live(&self, connection: u64) -> bool {
        matches!(
            lock(&self.links).links.get(&connection),
            Some(LinkPhase::Live)
        )
    }

    /// A waiter that must be [`Notified::enable`]d before the caller reads the state: `notified()`
    /// alone does not register, and `notify_waiters` only wakes registered waiters.
    pub(crate) fn notice(&self) -> Notified<'_> {
        self.changed.notified()
    }

    /// Wakes parked `connection_end` pulls when the owner retires.
    pub(crate) fn wake(&self) {
        self.changed.notify_waiters();
    }
}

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

/// Lifecycle state of a bounded scan's auto-stop timer.
///
/// Using an explicit state machine lets `arm_timer` and `abort_timer` coordinate purely under
/// `ScanLane.stop_timer` without ever nesting `HostState.scan` and `ScanLane.stop_timer`.
enum StopTimer {
    Unarmed,
    Armed(tauri::async_runtime::JoinHandle<()>),
    Aborted,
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
    stop_timer: StdMutex<StopTimer>,
}

impl ScanLane {
    pub(crate) fn is_detached(&self) -> bool {
        self.detached.load(Ordering::Acquire)
    }

    pub(crate) fn is_stop_confirmed(&self) -> bool {
        self.stop_confirmed.load(Ordering::Acquire)
    }

    /// Whether the underlying native scan has ended (via stop receipt, native end event even
    /// after local `detach_scan`, or non-detached delivery ending).
    pub(crate) fn is_natively_ended(&self) -> bool {
        self.is_stop_confirmed()
            || self.delivery.is_native_ended()
            || (!self.is_detached() && !self.delivery.is_scanning())
    }

    fn arm_timer(&self, handle: tauri::async_runtime::JoinHandle<()>) {
        let to_abort = {
            let mut slot = lock(&self.stop_timer);
            match std::mem::replace(&mut *slot, StopTimer::Unarmed) {
                StopTimer::Unarmed => {
                    *slot = StopTimer::Armed(handle);
                    None
                }
                StopTimer::Aborted => {
                    *slot = StopTimer::Aborted;
                    Some(handle)
                }
                StopTimer::Armed(previous) => {
                    *slot = StopTimer::Armed(handle);
                    Some(previous)
                }
            }
        };
        if let Some(handle) = to_abort {
            handle.abort();
        }
    }

    fn abort_timer(&self) {
        let handle = {
            let mut slot = lock(&self.stop_timer);
            match std::mem::replace(&mut *slot, StopTimer::Aborted) {
                StopTimer::Armed(handle) => Some(handle),
                StopTimer::Unarmed | StopTimer::Aborted => None,
            }
        };
        if let Some(handle) = handle {
            handle.abort();
        }
    }
}

impl Drop for ScanLane {
    fn drop(&mut self) {
        self.abort_timer();
    }
}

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
    /// `true` once the owning connection ended; kept temporarily for draining buffered values,
    /// excluded from `status()`/`initialize()`, and bounded by `MAX_DRAINING_SUBSCRIPTIONS`.
    pub(crate) disconnected: bool,
    /// Monotonic sequence assigned when marked disconnected so eviction drops the oldest first.
    pub(crate) disconnected_seq: Option<u64>,
}

impl HostState {
    pub(crate) fn new(bleng: Arc<Bleng>, capabilities: BackendCapabilities) -> Self {
        let adapter = AdapterWatch::default();
        adapter.track(&bleng.adapter_snapshot());
        Self {
            owner: StdMutex::new(Some(bleng)),
            choice: None,
            capabilities,
            retirement: Retirement::default(),
            owner_generation: AtomicU64::new(1),
            reopen_lock: AsyncMutex::new(()),
            submissions: StdMutex::new(SubmissionTable::default()),
            bond_lanes: StdMutex::new(HashMap::new()),
            companion_presence: StdMutex::new(None),
            adapter,
            next_operation: AtomicU64::new(1),
            next_disconnected_seq: AtomicU64::new(1),
            scan: StdMutex::new(None),
            links: LinkRegistry::default(),
            subscriptions: StdMutex::new(HashMap::new()),
            permission_ask: Arc::new(|| {}),
        }
    }

    pub(crate) async fn lock_reopen(&self) -> AsyncMutexGuard<'_, ()> {
        self.reopen_lock.lock().await
    }

    /// Installs how this host asks for its radio permission.
    ///
    /// The default is "nothing to ask", which is what every test and every non-Android platform
    /// wants; the Android plugin setup replaces it with the real dialog request.
    pub(crate) fn with_permission_ask(mut self, ask: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.permission_ask = ask;
        self
    }

    pub(crate) fn with_choice(mut self, choice: bleng::provider::BackendChoice) -> Self {
        self.choice = Some(choice);
        self
    }

    pub(crate) fn choice(&self) -> Option<bleng::provider::BackendChoice> {
        self.choice
    }

    /// Replaces a cleanly retired owner with a freshly assembled one so a batched test session
    /// can run sequential independent owners inside one app process after resource-zero cleanup.
    /// Returns the new monotonic owner generation for tasks bound to the reopened owner.
    pub(crate) fn install_reopened(&self, bleng: Arc<Bleng>) -> Result<u64, String> {
        if !self.is_retired() {
            return Err("cannot reopen while the previous BLE owner is still live".to_owned());
        }
        let mut owner_guard = lock(&self.owner);
        if owner_guard.is_some() {
            return Err("cannot reopen while the previous BLE owner is still held".to_owned());
        }
        // Advance generation before clearing or seeding reopened state so any detached task from
        // the prior owner sees the mismatch under the same locks before it can mutate anything.
        let generation = self.owner_generation.fetch_add(1, Ordering::AcqRel) + 1;
        let old_submissions: Vec<_> = {
            let mut table = lock(&self.submissions);
            table
                .entries
                .drain()
                .map(|(_, slot)| slot.submitted)
                .collect()
        };
        lock(&self.bond_lanes).clear();
        let old_presence = lock(&self.companion_presence).take();
        let old_scan = lock(&self.scan).take();
        self.links.clear();
        let old_subscriptions: Vec<_> = lock(&self.subscriptions)
            .drain()
            .map(|(_, entry)| entry)
            .collect();
        self.adapter.track(&bleng.adapter_snapshot());
        *owner_guard = Some(bleng);
        self.retirement.reset();
        drop(owner_guard);
        for submitted in old_submissions {
            detach_submitted(&submitted);
        }
        for entry in old_subscriptions {
            entry.delivery.detach();
        }
        if let Some(presence) = old_presence {
            presence.detach();
        }
        if let Some(scan) = old_scan {
            scan.abort_timer();
            scan.delivery.detach();
        }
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
        if self.is_retired() {
            return Err(Failure::shutting_down());
        }
        lock(&self.owner).clone().ok_or_else(Failure::shutting_down)
    }

    /// Takes the owner out for shutdown. Later commands refuse instead of resurrecting it.
    pub(crate) fn take_owner(&self) -> Option<Arc<Bleng>> {
        self.retirement.begin();
        let taken = lock(&self.owner).take();
        if taken.is_some() {
            // Advance generation as soon as retirement begins so detached watchers from this owner
            // stop mutating host bookkeeping immediately.
            self.owner_generation.fetch_add(1, Ordering::AcqRel);
        }
        // Wake parked adapter and connection_end pulls so they observe retirement immediately.
        self.adapter.wake();
        self.links.wake();
        let cleared_submissions: Vec<_> = {
            let mut table = lock(&self.submissions);
            table
                .entries
                .drain()
                .map(|(_, slot)| slot.submitted)
                .collect()
        };
        for submitted in cleared_submissions {
            detach_submitted(&submitted);
        }
        lock(&self.bond_lanes).clear();
        let subscriptions: Vec<_> = lock(&self.subscriptions)
            .drain()
            .map(|(_, entry)| entry)
            .collect();
        for entry in subscriptions {
            entry.delivery.detach();
        }
        let presence = lock(&self.companion_presence).take();
        if let Some(presence) = presence {
            presence.detach();
        }
        let scan = lock(&self.scan).take();
        if let Some(scan) = scan {
            scan.abort_timer();
            scan.delivery.detach();
        }
        taken
    }

    /// Whether the owner was taken for shutdown.
    pub(crate) fn is_retired(&self) -> bool {
        self.retirement.is_retired()
    }

    /// Takes the owner and returns what retiring it released.
    ///
    /// Cancel-safe: `owner.shutdown()` is driven inside a detached task with a drop guard so
    /// cancelling one caller's IPC future (for example a closing webview) never aborts teardown or
    /// strands `RunEvent::Exit`'s `wait_outcome().await`.
    pub(crate) async fn retire(self: &Arc<Self>) -> Result<ShutdownView, Failure> {
        if let Some(owner) = self.take_owner() {
            struct RecordOnPanic {
                state: Arc<HostState>,
                recorded: bool,
            }
            impl Drop for RecordOnPanic {
                fn drop(&mut self) {
                    if !self.recorded {
                        self.state
                            .retirement
                            .record(Err(Failure::host(bleng::BlengError::WorkerStopped)));
                    }
                }
            }
            let state = Arc::clone(self);
            tauri::async_runtime::spawn(async move {
                let mut guard = RecordOnPanic {
                    state: Arc::clone(&state),
                    recorded: false,
                };
                let outcome = owner.shutdown().await.map_err(Failure::host);
                guard.recorded = true;
                state.retirement.record(outcome);
            });
        }
        self.retirement.wait_outcome().await
    }

    fn next_operation(&self) -> u64 {
        self.next_operation.fetch_add(1, Ordering::Relaxed)
    }

    fn next_disconnected_seq(&self) -> u64 {
        self.next_disconnected_seq.fetch_add(1, Ordering::Relaxed)
    }

    /// Reserves a submission slot before submitting native work to `bleng`.
    ///
    /// Checks `is_retired()` and capacity under the submission lock so a full or retiring host
    /// never dispatches an unhandleable native operation. When at capacity, prunes ended unwaited
    /// scans and expired abandoned submissions before rejecting.
    pub(crate) fn reserve_submission(&self) -> CommandResult<SubmissionReservation<'_>> {
        let mut pruned = Vec::new();
        let reserved = {
            let mut table = lock(&self.submissions);
            if self.is_retired() {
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

    /// Prunes ended unwaited scan starts and untouched submissions older than `ttl`.
    #[allow(dead_code)]
    pub(crate) fn prune_submissions_older_than(&self, ttl: Duration) -> usize {
        let pruned = lock(&self.submissions).prune_locked(ttl);
        let count = pruned.len();
        for submitted in pruned {
            detach_submitted(&submitted);
        }
        count
    }

    /// Drops any unwaited `ScanStart` submission whose scan already ended natively so it cannot
    /// permanently pin the backend scan lane, and reports any unwaited scan still active.
    pub(crate) fn pending_scan_session(&self) -> Option<ScanSessionId> {
        let mut active = None;
        let mut stale_deliveries = Vec::new();
        {
            let mut table = lock(&self.submissions);
            table.entries.retain(|_, slot| {
                let Submitted::ScanStart { delivery, .. } = &slot.submitted else {
                    return true;
                };
                if delivery.is_ended() {
                    stale_deliveries.push(Arc::clone(delivery));
                    return false;
                }
                if let Some(session) = delivery.observed_scan_id() {
                    if delivery.is_scanning() {
                        active = Some(session);
                        true
                    } else {
                        // The unwaited scan already ended natively; drop the stale delivery handle.
                        stale_deliveries.push(Arc::clone(delivery));
                        false
                    }
                } else {
                    true
                }
            });
        }
        for delivery in stale_deliveries {
            delivery.detach();
        }
        active
    }

    /// Starts an active `wait_*` on one submission, keeping it protected from idle pruning while
    /// awaited and allowing `cancel_operation` to reach the same operation concurrently.
    pub(crate) fn begin_wait(&self, operation: u64) -> Result<WaitGuard<'_>, Failure> {
        let mut table = lock(&self.submissions);
        let Some(slot) = table.entries.get_mut(&operation) else {
            return Err(Failure::unknown_operation(operation));
        };
        let had_concurrent_wait = slot.active_waits > 0;
        slot.active_waits += 1;
        slot.wait_epoch = slot.wait_epoch.wrapping_add(1);
        let wait_epoch = slot.wait_epoch;
        slot.last_touched = Instant::now();
        Ok(WaitGuard {
            state: self,
            operation,
            submitted: slot.submitted.clone(),
            had_concurrent_wait,
            wait_epoch,
            finished: false,
        })
    }

    /// One submission by the id the window was given, or the typed "unknown" failure.
    pub(crate) fn submission_or_unknown(&self, operation: u64) -> Result<Submitted, Failure> {
        let mut table = lock(&self.submissions);
        let Some(slot) = table.entries.get_mut(&operation) else {
            return Err(Failure::unknown_operation(operation));
        };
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
        mut wait_guard: WaitGuard<'_>,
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

    pub(crate) fn put_bond_lane(&self, operation: u64, lane: Arc<BondProgressDelivery>) {
        let mut guard = lock(&self.bond_lanes);
        if self.is_retired() {
            return;
        }
        while guard.len() >= MAX_BOND_LANES {
            let Some(&oldest) = guard.keys().min() else {
                break;
            };
            guard.remove(&oldest);
        }
        guard.insert(operation, lane);
    }

    pub(crate) fn bond_lane(&self, operation: u64) -> Option<Arc<BondProgressDelivery>> {
        lock(&self.bond_lanes).get(&operation).cloned()
    }

    pub(crate) fn retire_bond_lane(&self, operation: u64) {
        lock(&self.bond_lanes).remove(&operation);
    }

    pub(crate) fn set_companion_presence(&self, lane: Arc<CompanionPresenceDelivery>) {
        let (detach_new, previous) = {
            let mut guard = lock(&self.companion_presence);
            if self.is_retired() {
                (true, None)
            } else {
                (false, guard.replace(Arc::clone(&lane)))
            }
        };
        if detach_new {
            lane.detach();
            return;
        }
        if let Some(previous) = previous {
            previous.detach();
        }
    }

    pub(crate) fn companion_presence_lane(&self) -> Option<Arc<CompanionPresenceDelivery>> {
        lock(&self.companion_presence).clone()
    }

    pub(crate) fn detach_companion_presence(&self) {
        let lane = lock(&self.companion_presence).take();
        if let Some(lane) = lane {
            lane.detach();
        }
    }

    /// Retires the installed companion-presence lane only if it is still `expected`.
    pub(crate) fn retire_companion_presence_if(&self, expected: &Arc<CompanionPresenceDelivery>) {
        let taken = {
            let mut guard = lock(&self.companion_presence);
            if guard
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, expected))
            {
                guard.take()
            } else {
                None
            }
        };
        if let Some(lane) = taken {
            lane.detach();
        }
    }

    /// Installs the scan lane a confirmed start came with, and arms the stop it asked for.
    ///
    /// Checks `is_retired()` under the lock and refuses to overwrite a live newer scan with an
    /// already-ended stale lane. Never nests `self.scan` and `lane.stop_timer`.
    pub(crate) fn install_scan(
        self: &Arc<Self>,
        session: ScanSessionId,
        delivery: Arc<ScanDelivery>,
        stop_after_ms: Option<u64>,
    ) {
        let lane = Arc::new(ScanLane {
            session,
            delivery: Arc::clone(&delivery),
            detached: AtomicBool::new(false),
            stop_confirmed: AtomicBool::new(false),
            stop_timer: StdMutex::new(StopTimer::Unarmed),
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
        let Some(millis) = stop_after_ms else {
            return;
        };
        let state = Arc::clone(self);
        let handle = tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(millis)).await;
            let Some(current) = state.scan_lane() else {
                return;
            };
            if current.session != session {
                return;
            }
            if let Ok(bleng) = state.owner()
                && let Ok(op) = bleng.begin_stop_scan(current.session)
                && op.wait(SCAN_START_TIMEOUT_MS).await.is_ok()
            {
                state.mark_scan_stopped(current.session);
            }
        });
        lane.arm_timer(handle);
    }

    pub(crate) fn scan_lane(&self) -> Option<Arc<ScanLane>> {
        lock(&self.scan).clone()
    }

    /// Takes the lane only when it is the scan the caller named, so a bounded scan never stops
    /// a newer one. Drops `self.scan` before aborting `lane.stop_timer`.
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

    /// Installs the link a confirmed connect came with, and pumps its end into the retained
    /// registry.
    pub(crate) fn install_link(
        self: &Arc<Self>,
        connection: ConnectionId,
        lane: Arc<ConnectionLane>,
    ) {
        let generation = self.owner_generation();
        if self.is_retired() {
            return;
        }
        self.links.track(connection.value);
        let state = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let view = match lane.next_end().await {
                Ok(end) => ConnectionEndedView::new(connection, end),
                Err(_) => {
                    let failure = Failure::host(bleng::BlengError::TransportFault);
                    ConnectionEndedView {
                        connection: connection.value.to_string(),
                        reason: bleng_core::ConnectionEndReason::OwnerClosed,
                        message: Some(failure.message.clone()),
                        failure: Some(failure),
                    }
                }
            };
            // Record the link end first, mark this connection's subscriptions as
            // disconnected-draining so `status()` stops reporting them while buffered unread
            // values + `Ended(ConnectionClosed)` remain drainable up to the cap, and THEN wake
            // `connection_end` waiters so no caller waking from `connection_end` can race against
            // a stale live subscription in `status()`. Skip all of it if the owner retired or was
            // reopened to a newer generation.
            if state.links.record_end_if_generation(
                &state.owner_generation,
                generation,
                connection.value,
                view,
            ) {
                state.mark_connection_subscriptions_disconnected_for_generation(
                    Some(generation),
                    connection.value,
                );
                state.links.notify_waiters();
            }
        });
    }

    /// Evicts oldest disconnected/draining subscriptions past `MAX_DRAINING_SUBSCRIPTIONS`,
    /// returning their delivery lanes so the caller can detach them outside the map lock.
    fn evict_draining_locked(
        map: &mut HashMap<u64, SubscriptionEntry>,
    ) -> Vec<Arc<NotificationDelivery>> {
        let mut draining: Vec<(u64, u64)> = map
            .iter()
            .filter_map(|(&id, entry)| {
                entry
                    .disconnected
                    .then_some((entry.disconnected_seq.unwrap_or(0), id))
            })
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
        self.mark_connection_subscriptions_disconnected_for_generation(None, connection);
    }

    fn mark_connection_subscriptions_disconnected_for_generation(
        &self,
        expected_generation: Option<u64>,
        connection: u64,
    ) {
        let mut to_detach = Vec::new();
        {
            let mut guard = lock(&self.subscriptions);
            if expected_generation.is_some_and(|expected| self.owner_generation() != expected) {
                return;
            }
            let mut remove_detached = Vec::new();
            for (&id, entry) in guard.iter_mut() {
                if entry.target.connection != connection {
                    continue;
                }
                if entry.detached {
                    remove_detached.push(id);
                } else if !entry.disconnected {
                    entry.disconnected = true;
                    entry.disconnected_seq = Some(self.next_disconnected_seq());
                }
            }
            for id in remove_detached {
                if let Some(entry) = guard.remove(&id) {
                    to_detach.push(entry.delivery);
                }
            }
            to_detach.extend(Self::evict_draining_locked(&mut guard));
        }
        for delivery in to_detach {
            delivery.detach();
        }
    }

    /// Installs the subscription lane a confirmed enable came with.
    pub(crate) fn install_subscription(&self, subscription: u64, entry: SubscriptionEntry) {
        let connection = entry.target.connection;
        let (detach_new, replaced, evicted) = {
            let mut guard = lock(&self.subscriptions);
            if self.is_retired() {
                (Some(entry.delivery), None, Vec::new())
            } else {
                let replaced = guard.insert(subscription, entry).map(|old| old.delivery);
                let evicted = Self::evict_draining_locked(&mut guard);
                (None, replaced, evicted)
            }
        };
        if let Some(delivery) = detach_new {
            delivery.detach();
            return;
        }
        if let Some(delivery) = replaced {
            delivery.detach();
        }
        for delivery in evicted {
            delivery.detach();
        }
        // If the link ended before or during `install_subscription`, mark this entry disconnected
        // immediately so it does not linger in `status()` or bypass the draining cap.
        if !self.links.is_live(connection) {
            self.mark_connection_subscriptions_disconnected(connection);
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

    pub(crate) fn retire_subscription_if_disconnected(&self, subscription: u64) {
        let removed = {
            let mut guard = lock(&self.subscriptions);
            if guard
                .get(&subscription)
                .is_some_and(|entry| entry.disconnected)
            {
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
                Some(entry) if entry.disconnected => {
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

    /// Spends a generic wait's id, and settles any subscription disable or scan stop completion.
    ///
    /// Both tables this rule touches live here, so the rule does too. A caller deadline is not a
    /// completion: the disable may still finish, and a failed disable on a live link leaves the
    /// subscription open and still pullable.
    pub(crate) fn finish_generic_wait<T>(
        &self,
        wait_guard: WaitGuard<'_>,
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
                    self.retire_subscription_if_disconnected(subscription);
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

    /// The entry *without* removing it: a pull awaits outside the lock, and a terminal stays
    /// readable until the caller retires the subscription.
    pub(crate) fn subscription(&self, subscription: u64) -> Option<SubscriptionEntry> {
        lock(&self.subscriptions).get(&subscription).cloned()
    }

    pub(crate) fn subscription_views(&self) -> Vec<SubscriptionView> {
        let mut entries: Vec<(u64, Option<NotificationMode>)> = lock(&self.subscriptions)
            .iter()
            .filter(|(_, entry)| !entry.disconnected)
            .map(|(id, entry)| (*id, entry.actual_mode))
            .collect();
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

/// A poisoned bookkeeping lock is a bug, not a reason to fail a command: the data it guards is a
/// plain map of handles, and refusing every later command would be worse than continuing.
fn lock<T>(mutex: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A caller's own budget expiring or an invalid timeout must not remove the submission entry while
/// the operation is still in flight.
fn is_caller_deadline(failure: &Failure) -> bool {
    failure.code == "bleng.timeout" || failure.code == "invalid_timeout"
}

/// The one owner's state, as a Rust entry point reaches it when managed.
pub(crate) fn try_shared<R: Runtime>(app: &AppHandle<R>) -> Option<Arc<HostState>> {
    use tauri::Manager as _;
    app.try_state::<Arc<HostState>>()
        .map(|state| Arc::clone(state.inner()))
}

/// The one owner's state, as a Rust entry point reaches it.
///
/// A command gets this through `tauri::State`; `shutdown` and `adapter_next` take an `AppHandle`, so
/// they look up the same managed state instead. One instance either way.
pub(crate) fn shared<R: Runtime>(app: &AppHandle<R>) -> Arc<HostState> {
    use tauri::Manager as _;
    app.state::<Arc<HostState>>().inner().clone()
}
