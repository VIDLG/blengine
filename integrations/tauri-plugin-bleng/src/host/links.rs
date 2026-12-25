use super::*;
use bleng::lanes::GattSessionValidity;

/// How many ended links a window can still read.
const MAX_RETAINED_ENDS: usize = 32;

/// Replaced discoveries and discoveries on ended links remain observable up to this bound.
const MAX_RETAINED_GATT: usize = 32;

/// ResourceScope issues increasing session ids. A late discovery receipt must not undo
/// invalidation of that session or supersede a newer discovery on the same link.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct GattEpoch {
    pub(super) session: u64,
    pub(super) invalidated: bool,
}

impl GattEpoch {
    pub(super) fn supersedes(self, session: u64) -> bool {
        session < self.session || (session == self.session && self.invalidated)
    }
}

/// What this window knows about one link.
#[derive(Clone)]
enum LinkPhase {
    /// The link is live, so `status` lists it and `connection_end` waits for its end.
    Live(GattEpoch, Option<GattSessionValidity>),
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
    // Session ids increase across links. Only a confirmed pair proves which link owned a session.
    past_gatt: VecDeque<((u64, u64), GattSessionValidity)>,
}

impl LinkBook {
    fn retain_gatt(&mut self, connection: u64, session: u64, validity: GattSessionValidity) {
        self.past_gatt.push_back(((connection, session), validity));
        if self.past_gatt.len() > MAX_RETAINED_GATT {
            self.past_gatt.pop_front();
        }
    }
}

impl LinkRegistry {
    /// Records a newly live link. `status` lists it from now on.
    pub(crate) fn track(&self, connection: u64) {
        lock(&self.links)
            .links
            .insert(connection, LinkPhase::Live(GattEpoch::default(), None));
    }

    pub(super) fn epoch(&self, connection: u64) -> Option<GattEpoch> {
        match lock(&self.links).links.get(&connection) {
            Some(LinkPhase::Live(epoch, validity)) => Some(GattEpoch {
                session: epoch.session,
                invalidated: epoch.invalidated
                    || validity
                        .as_ref()
                        .is_some_and(GattSessionValidity::is_invalidated),
            }),
            _ => None,
        }
    }

    pub(crate) fn current_session(&self, connection: u64) -> Option<u64> {
        self.epoch(connection)
            .filter(|epoch| epoch.session != 0 && !epoch.invalidated)
            .map(|epoch| epoch.session)
    }

    pub(crate) fn gatt_validity(
        &self,
        connection: u64,
        session: u64,
    ) -> CommandResult<GattSessionValidity> {
        let book = lock(&self.links);
        let link = book.links.get(&connection);
        if let Some(LinkPhase::Live(epoch, Some(validity))) = link
            && epoch.session == session
        {
            return Ok(validity.clone());
        }
        if let Some((_, validity)) = book
            .past_gatt
            .iter()
            .find(|(key, _)| *key == (connection, session))
        {
            return Ok(validity.clone());
        }
        if link.is_none() {
            return Err(Failure::unknown_connection(connection));
        }
        Err(Failure::host(bleng::BlengError::NotReady {
            reason: bleng::BlengNotReadyReason::GattNotReady,
        }))
    }

    pub(super) fn advance_gatt(
        &self,
        connection: u64,
        next: GattEpoch,
        validity: Option<GattSessionValidity>,
    ) -> bool {
        let mut book = lock(&self.links);
        if let Some(LinkPhase::Live(epoch, current)) = book.links.get_mut(&connection)
            && next > *epoch
        {
            let previous = std::mem::replace(epoch, next);
            // A refresh or notification end can advance the same session to invalidated.
            // Keep its signal alongside the epoch until a newer session takes its place.
            if previous.session != next.session
                && let Some(old) = std::mem::replace(current, validity)
            {
                book.retain_gatt(connection, previous.session, old);
            }
            return true;
        }
        // A successful receipt may be claimed after its replacement or the link end.
        if let Some(validity) = validity {
            book.retain_gatt(connection, next.session, validity);
        }
        false
    }

    pub(crate) fn clear(&self) {
        let mut book = lock(&self.links);
        book.links.clear();
        book.order.clear();
        book.past_gatt.clear();
    }

    /// Links `status` lists: live only, never an ended one.
    pub(crate) fn live(&self) -> Vec<u64> {
        let mut ids: Vec<u64> = lock(&self.links)
            .links
            .iter()
            .filter(|(_, phase)| matches!(phase, LinkPhase::Live(..)))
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
        let previous = book
            .links
            .insert(connection, LinkPhase::Ended(Box::new(end)));
        if !matches!(previous, Some(LinkPhase::Ended(_))) {
            book.order.push_back(connection);
        }
        if let Some(LinkPhase::Live(epoch, Some(validity))) = previous {
            book.retain_gatt(connection, epoch.session, validity);
        }
        while book.order.len() > MAX_RETAINED_ENDS {
            let Some(oldest) = book.order.pop_front() else {
                break;
            };
            book.links.remove(&oldest);
        }
        true
    }

    /// The retained end of one link, if this window can still read it.
    pub(crate) fn retained(&self, connection: u64) -> Option<ConnectionEndedView> {
        match lock(&self.links).links.get(&connection) {
            Some(LinkPhase::Ended(end)) => Some((**end).clone()),
            Some(LinkPhase::Live(..)) | None => None,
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

    /// Wakes parked `connection_end` pulls after a link end or owner retirement.
    pub(crate) fn wake(&self) {
        self.changed.notify_waiters();
    }
}

impl HostState {
    pub(crate) fn gatt_discovered(
        &self,
        connection: u64,
        session: u64,
        validity: GattSessionValidity,
    ) {
        self.advance_gatt(
            connection,
            GattEpoch {
                session,
                invalidated: validity.is_invalidated(),
            },
            Some(validity),
        );
    }

    pub(crate) fn gatt_invalidated(&self, connection: u64, session: u64) {
        self.advance_gatt(
            connection,
            GattEpoch {
                session,
                invalidated: true,
            },
            None,
        );
    }

    fn advance_gatt(
        &self,
        connection: u64,
        next: GattEpoch,
        validity: Option<GattSessionValidity>,
    ) {
        if self.links.advance_gatt(connection, next, validity) {
            self.drain_subscriptions(None, connection, Some(next));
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
                state.drain_subscriptions(Some(generation), connection.value, None);
                state.links.wake();
            }
        });
    }
}
