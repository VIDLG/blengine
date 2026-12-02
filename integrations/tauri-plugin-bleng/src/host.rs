//! One owner per app, plus the few handles a window needs to `wait`/`cancel`/`next`.
//!
//! This is the adapter's own bookkeeping, not a session: there is no lease, no reattach and no
//! carrier. The owner mutex serialises commands so two invokes cannot interleave inside it. A window
//! keeps five things, each with one owner here:
//!
//! - the **submissions** no `wait_*` has consumed yet (`operations`, plus `bonds` for a progress lane
//!   that outlives its receipt);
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

use bleng_host::{
    AdapterSnapshot, BondProgressDelivery, CompanionPresenceDelivery, Host, NotificationDelivery,
    ScanHandle, ScanSessionId,
};
use bleng_protocol::NotificationModeStateDto;
use tokio::sync::{Mutex, MutexGuard, Notify, futures::Notified};

use crate::error::Failure;
use crate::models::{ConnectionEndedView, ShutdownView, SubscriptionView};
use crate::pending::Submitted;
use bleng_protocol::AdapterDto;

/// How many ended links a window can still read.
///
/// A webview reload subscribes after the fact, so an end that happened while no listener existed
/// would otherwise be lost. The retained answer is what closes that; the cap keeps a long session
/// from growing the map without limit (the oldest end is dropped, not the newest).
const MAX_RETAINED_ENDS: usize = 32;

/// The app's single BLE owner and everything a window holds against it.
pub(crate) struct HostState {
    /// `None` only after shutdown, or on a mobile host before the platform delivered a backend.
    owner: Mutex<Option<Host>>,
    /// Signalled when a mobile host delivers a backend. A host that assembled its owner never
    /// waits on it.
    ready: Notify,
    /// Set once the owner has been taken for shutdown, so a later command refuses instead of
    /// waiting for a delivery that can never come.
    retired: AtomicBool,
    /// The resources the first shutdown retired, so a redundant call can answer with the same
    /// evidence instead of an empty map (an empty map cannot be told apart from "nothing to prove").
    retired_resources: StdMutex<Option<ShutdownView>>,
    /// Every submission no `wait_*` has consumed yet, by the id the window was given.
    operations: StdMutex<HashMap<u64, Submitted>>,
    /// Bond progress lanes, which outlive `wait_operation`: a window may read the receipt first and
    /// still pull interim states afterwards (or the other way round).
    bonds: StdMutex<HashMap<u64, Arc<BondProgressDelivery>>>,
    /// The one companion-presence lane this window opened, if any.
    companion_presence: StdMutex<Option<Arc<CompanionPresenceDelivery>>>,
    /// The newest adapter snapshot this window observed, and the version that identifies it.
    ///
    /// `Host::adapter_snapshot` is the state at *assembly*: a host owns no pump, so it cannot keep
    /// it current. The plugin's adapter lane does, which is why the window keeps its own copy.
    pub(crate) adapter: AdapterWatch,
    next_operation: AtomicU64,
    scan: StdMutex<Option<Arc<ScanLane>>>,
    /// Every link this window still knows about, and the waiter a `connection_end` pull parks on.
    pub(crate) links: LinkRegistry,
    subscriptions: StdMutex<HashMap<u64, SubscriptionEntry>>,
}

/// What this window knows about one link.
#[derive(Clone)]
enum LinkPhase {
    /// The link is live, so `status` lists it and `connection_end` waits for its end.
    Live,
    /// The end fact, retained so a window that subscribed late (a webview reload) still reads it.
    Ended(ConnectionEndedView),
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

    /// Records one link's end and wakes any pending `connection_end` pull.
    ///
    /// The same end is recorded again if the watcher is re-run (it is idempotent): one answer per
    /// connection, and the retention order keeps the newest.
    pub(crate) fn record_end(&self, connection: u64, end: ConnectionEndedView) {
        {
            let mut book = lock(&self.links);
            let first_end = !matches!(book.links.get(&connection), Some(LinkPhase::Ended(_)));
            book.links.insert(connection, LinkPhase::Ended(end));
            if first_end {
                book.order.push_back(connection);
            }
            while book.order.len() > MAX_RETAINED_ENDS {
                let Some(oldest) = book.order.pop_front() else {
                    break;
                };
                book.links.remove(&oldest);
            }
        }
        self.changed.notify_waiters();
    }

    /// The retained end of one link, if this window can still read it.
    pub(crate) fn retained(&self, connection: u64) -> Option<ConnectionEndedView> {
        match lock(&self.links).links.get(&connection) {
            Some(LinkPhase::Ended(end)) => Some(end.clone()),
            Some(LinkPhase::Live) | None => None,
        }
    }

    /// Whether this window may still hear about the link: live or ended-but-retained.
    pub(crate) fn knows(&self, connection: u64) -> bool {
        lock(&self.links).links.contains_key(&connection)
    }

    /// A waiter that must be [`Notified::enable`]d before the caller reads the state: `notified()`
    /// alone does not register, and `notify_waiters` only wakes registered waiters.
    pub(crate) fn notice(&self) -> Notified<'_> {
        self.changed.notified()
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
    latest: StdMutex<Option<AdapterDto>>,
    version: AtomicU64,
    changed: Notify,
}

impl AdapterWatch {
    /// Records one observation — the owner's assembly-time snapshot or a lane update — and wakes
    /// every parked pull. One write path means there is exactly one place that decides what a
    /// snapshot is on the wire ([`AdapterDto`]).
    pub(crate) fn track(&self, snapshot: &AdapterSnapshot) {
        *lock(&self.latest) = Some(AdapterDto::from(snapshot));
        self.version.fetch_add(1, Ordering::AcqRel);
        self.changed.notify_waiters();
    }

    /// The newest snapshot, if one was observed.
    pub(crate) fn latest(&self) -> Option<AdapterDto> {
        lock(&self.latest).clone()
    }

    /// The version that identifies [`Self::latest`]; `0` means "nothing observed yet".
    pub(crate) fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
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

/// A running scan: its session, plus the lane a `scan_next` pull reads.
///
/// The handle is shared because the command clones it out and awaits *outside* the bookkeeping
/// lock. That is also what makes a second concurrent pull a typed `busy` instead of a deadlock:
/// the host lane owns the single-consumer guard.
pub(crate) struct ScanLane {
    pub(crate) session: ScanSessionId,
    pub(crate) handle: Arc<ScanHandle>,
}

/// One live subscription as this window knows it: the reported mode and the pull lane.
#[derive(Clone)]
pub(crate) struct SubscriptionEntry {
    pub(crate) actual_mode: Option<NotificationModeStateDto>,
    pub(crate) delivery: Arc<NotificationDelivery>,
}

impl HostState {
    pub(crate) fn new(host: Host) -> Self {
        Self::with_owner(Some(host))
    }

    /// A state with no owner yet. Only a mobile host that delivers its own owner uses it: every
    /// command waits for [`HostState::deliver`] instead of refusing. Android installs eagerly and
    /// never reaches this constructor.
    #[cfg(not(target_os = "android"))]
    pub(crate) fn awaiting_owner() -> Self {
        Self::with_owner(None)
    }

    fn with_owner(host: Option<Host>) -> Self {
        let adapter = AdapterWatch::default();
        // An owner that already exists has answered `initialize`, so its snapshot is the window's
        // starting point: one observation, one version, before any lane is running.
        if let Some(host) = host.as_ref() {
            adapter.track(host.adapter_snapshot());
        }
        Self {
            owner: Mutex::new(host),
            ready: Notify::new(),
            retired: AtomicBool::new(false),
            retired_resources: StdMutex::new(None),
            operations: StdMutex::new(HashMap::new()),
            bonds: StdMutex::new(HashMap::new()),
            companion_presence: StdMutex::new(None),
            adapter,
            next_operation: AtomicU64::new(1),
            scan: StdMutex::new(None),
            links: LinkRegistry::default(),
            subscriptions: StdMutex::new(HashMap::new()),
        }
    }

    /// The one owner. Held for the duration of one command, which is also the host's own
    /// single-operation contract.
    pub(crate) async fn owner(&self) -> MutexGuard<'_, Option<Host>> {
        self.owner.lock().await
    }

    /// The one owner, waiting for a mobile host to deliver one. A host that assembled its owner
    /// never blocks here, because it delivered the owner before the plugin finished setting up.
    ///
    /// A retired owner ends the wait: only a *pending delivery* waits. Without that distinction a
    /// command issued after shutdown would hang forever instead of refusing.
    pub(crate) async fn wait_owner(&self) -> MutexGuard<'_, Option<Host>> {
        loop {
            {
                let guard = self.owner.lock().await;
                if guard.is_some() || self.retired.load(Ordering::Acquire) {
                    return guard;
                }
            }
            self.ready.notified().await;
        }
    }

    /// Takes the owner out for shutdown. Later commands refuse instead of resurrecting it.
    pub(crate) async fn take_owner(&self) -> Option<Host> {
        self.retired.store(true, Ordering::Release);
        // Wake an adapter pull so it observes retirement instead of waiting out its deadline.
        self.adapter.wake();
        self.owner.lock().await.take()
    }

    /// Installs the owner a mobile host delivered. A second delivery — or one that arrives after
    /// shutdown — is refused rather than replacing or resurrecting an owner.
    pub(crate) async fn deliver(&self, host: Host) -> Result<(), Failure> {
        let mut guard = self.owner.lock().await;
        if guard.is_some() {
            return Err(Failure::lifecycle(
                "owner_active",
                "this app already has a live BLE owner",
            ));
        }
        if self.retired.load(Ordering::Acquire) {
            return Err(Failure::shutting_down());
        }
        // The platform's answer at assembly is a fact this window can hold before any lane exists:
        // the adapter watch records it, and the observation lane adds later changes.
        self.adapter.track(host.adapter_snapshot());
        *guard = Some(host);
        drop(guard);
        self.ready.notify_one();
        Ok(())
    }

    /// Whether the owner was taken for shutdown.
    pub(crate) fn is_retired(&self) -> bool {
        self.retired.load(Ordering::Acquire)
    }

    /// Takes the owner and returns what retiring it released.
    ///
    /// A call that finds the owner already retired answers with the snapshot the first retirement
    /// produced, so a redundant call (a scene's own shutdown, then the app's exit hook) cannot turn
    /// real evidence into an empty map. Both entry points — the webview command and
    /// `tauri_plugin_bleng::shutdown` — go through here, so they cannot disagree.
    pub(crate) async fn retire(&self) -> Result<ShutdownView, Failure> {
        let Some(mut owner) = self.take_owner().await else {
            return Ok(self.retired_resources());
        };
        let retired = owner.shutdown().await.map_err(Failure::host)?;
        self.record_retired(retired.clone());
        Ok(retired)
    }

    /// Records what the first shutdown retired.
    fn record_retired(&self, resources: ShutdownView) {
        *lock(&self.retired_resources) = Some(resources);
    }

    /// What retirement released, for a call that found the owner already gone.
    fn retired_resources(&self) -> ShutdownView {
        lock(&self.retired_resources).clone().unwrap_or_default()
    }

    pub(crate) fn next_operation(&self) -> u64 {
        self.next_operation.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn put_submission(&self, operation: u64, submitted: Submitted) {
        lock(&self.operations).insert(operation, submitted);
    }

    /// The submission *without* removing it: `cancel_operation` must reach an operation whose own
    /// `wait_*` is inside its wait.
    pub(crate) fn pending(&self, operation: u64) -> Option<Arc<dyn crate::pending::Pending>> {
        lock(&self.operations)
            .get(&operation)
            .map(|entry| Arc::clone(&entry.entry().pending))
    }

    /// One submission, *without* consuming it: a `wait_*` awaits outside the lock and
    /// `cancel_operation` must still reach the same operation while that wait is in flight.
    pub(crate) fn submission(&self, operation: u64) -> Option<Submitted> {
        lock(&self.operations).get(&operation).cloned()
    }

    /// Spends one submission id, after its terminal was delivered.
    pub(crate) fn take_submission(&self, operation: u64) -> Option<Submitted> {
        lock(&self.operations).remove(&operation)
    }

    pub(crate) fn put_bond_lane(&self, operation: u64, lane: Arc<BondProgressDelivery>) {
        lock(&self.bonds).insert(operation, lane);
    }

    pub(crate) fn bond_lane(&self, operation: u64) -> Option<Arc<BondProgressDelivery>> {
        lock(&self.bonds).get(&operation).cloned()
    }

    pub(crate) fn retire_bond_lane(&self, operation: u64) {
        lock(&self.bonds).remove(&operation);
    }

    pub(crate) fn set_companion_presence(&self, lane: Arc<CompanionPresenceDelivery>) {
        *lock(&self.companion_presence) = Some(lane);
    }

    pub(crate) fn companion_presence(&self) -> Option<Arc<CompanionPresenceDelivery>> {
        lock(&self.companion_presence).clone()
    }

    pub(crate) fn set_scan(&self, lane: Arc<ScanLane>) {
        *lock(&self.scan) = Some(lane);
    }

    pub(crate) fn scan_lane(&self) -> Option<Arc<ScanLane>> {
        lock(&self.scan).clone()
    }

    /// Takes the lane only when it is the scan the caller named, so a bounded scan never stops
    /// a newer one.
    pub(crate) fn take_scan_if(&self, session: ScanSessionId) -> Option<Arc<ScanLane>> {
        let mut guard = lock(&self.scan);
        match guard.as_ref() {
            Some(lane) if lane.session == session => guard.take(),
            _ => None,
        }
    }

    pub(crate) fn is_scanning(&self) -> bool {
        lock(&self.scan).is_some()
    }

    /// The live scan's session, if this window owns one.
    pub(crate) fn scan_session(&self) -> Option<String> {
        lock(&self.scan)
            .as_ref()
            .map(|lane| lane.session.value.to_string())
    }

    pub(crate) fn track_subscription(&self, subscription: u64, entry: SubscriptionEntry) {
        lock(&self.subscriptions).insert(subscription, entry);
    }

    /// The entry *without* removing it: a pull awaits outside the lock, and a terminal stays
    /// readable until the caller retires the subscription.
    pub(crate) fn subscription(&self, subscription: u64) -> Option<SubscriptionEntry> {
        lock(&self.subscriptions).get(&subscription).cloned()
    }

    pub(crate) fn take_subscription(&self, subscription: u64) -> Option<SubscriptionEntry> {
        lock(&self.subscriptions).remove(&subscription)
    }

    pub(crate) fn subscription_views(&self) -> Vec<SubscriptionView> {
        let mut entries: Vec<(u64, Option<NotificationModeStateDto>)> = lock(&self.subscriptions)
            .iter()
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

/// The owner, or a typed refusal when the app is shutting down.
pub(crate) fn require_owner(guard: &Option<Host>) -> std::result::Result<&Host, Failure> {
    guard.as_ref().ok_or_else(Failure::shutting_down)
}
