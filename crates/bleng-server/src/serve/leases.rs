//! Lease bookkeeping: what a client owns, how it is told, and how it is torn down.
//!
//! A lease holds connections and subscriptions (per client), and the daemon holds the
//! bounded queue that carries frames to it. Eviction is fail-closed: an overflowing client
//! loses its session, and native cleanup is best effort afterwards.

use super::*;

pub(super) enum LeaseSend {
    Sent,
    Overflowed,
    /// The lease exists but its connection is in grace; skip this value and keep
    /// pumping so a reattach resumes delivery.
    Unavailable,
    Gone,
}

pub(super) enum SubscriptionRecord {
    Recorded(LeaseSend),
    /// The connection already ended and left the lease before `Subscribed` could be enqueued.
    ConnectionClosed,
}

pub(super) struct Lease {
    pub(super) sender: mpsc::Sender<ServerFrame>,
    pub(super) close: Arc<CloseFlag>,
    /// Monotonic lease identity preserved across `reattach` and unique across newly created leases.
    pub(super) lease_id: u64,
    /// Monotonic token uniquely identifying the currently attached carrier session.
    pub(super) session_token: u64,
    /// True only once `ServerFrame::Hello` has been enqueued for the currently attached session.
    pub(super) hello_completed: bool,
    pub(super) observing: bool,
    pub(super) owner: bool,
    /// None while attached; otherwise the start of the current carrier's grace window.
    pub(super) grace_since: Option<tokio::time::Instant>,
    pub(super) connections: HashMap<u64, LeaseConnection>,
    /// Subscriptions this lease enabled, by subscription id.
    pub(super) subscriptions: HashMap<u64, LeaseSubscription>,
    /// Pending background `auto_connect` operations (keyed by monotonic id) so they never
    /// head-of-line block the client session and are cancelled cleanly on `cancel` or teardown.
    pub(super) auto_connects: HashMap<u64, InFlightOperation>,
}

impl Lease {
    pub(super) fn connected(&self) -> bool {
        self.grace_since.is_none()
    }

    pub(super) fn public_label(&self) -> String {
        format!("lease-{}", self.lease_id)
    }
}

#[derive(Default)]
pub(super) struct LeaseConnection {
    /// A foreground change gets first claim on the end of the link or its old database.
    pub(super) change: Arc<tokio::sync::Mutex<()>>,
    pub(super) gatt:
        tokio::sync::watch::Sender<Option<(GattSessionId, bleng::lanes::GattSessionValidity)>>,
}

pub(super) struct LeaseSubscription {
    pub(super) target: Attribute,
    pub(super) delivery: Arc<NotificationDelivery>,
}

#[derive(Clone, Copy)]
pub(super) struct Attribute {
    pub(super) connection: u64,
    pub(super) session: u64,
    pub(super) characteristic: u64,
}

/// Native resources to release after a lease is gone: cancel pending background auto-connects,
/// disable its subscriptions first (they need the link), then disconnect its connections.
#[derive(Default)]
pub(super) struct Teardown {
    pub(super) connections: Vec<u64>,
    pub(super) subscriptions: Vec<(u64, u64, u64)>,
    pub(super) auto_connects: Vec<InFlightOperation>,
}

pub(super) enum AutoConnectRegisterError {
    LeaseGone,
    LimitReached,
    GlobalLimitReached,
}

impl DaemonState {
    /// Removes one lease under `self` lock, signals its carrier to close, checks whether it
    /// owned the active scan, and extracts its native teardown inventory.
    pub(super) fn remove_lease_locked(
        &mut self,
        id: &str,
    ) -> Option<(Option<ScanSessionId>, Teardown, bool)> {
        let lease = self.leases.remove(id)?;
        let expired = !lease.connected();
        lease.close.signal();
        let owned_session = self
            .scan
            .as_ref()
            .filter(|active| active.owner_lease_id == lease.lease_id)
            .map(|active| active.session);
        let teardown = Teardown::from(lease);
        Some((owned_session, teardown, expired))
    }

    pub(super) fn total_auto_connects(&self) -> usize {
        self.leases
            .values()
            .map(|lease| lease.auto_connects.len())
            .sum()
    }
}

impl From<Lease> for Teardown {
    fn from(lease: Lease) -> Self {
        Self {
            connections: lease.connections.into_keys().collect(),
            subscriptions: lease
                .subscriptions
                .into_iter()
                .filter(|(_, entry)| !entry.delivery.is_native_ended())
                .map(|(id, entry)| (id, entry.target.connection, entry.target.session))
                .collect(),
            auto_connects: lease.auto_connects.into_values().collect(),
        }
    }
}

impl Lease {
    pub(super) fn try_send(&self, frame: ServerFrame) -> LeaseSend {
        if !self.connected() || !self.hello_completed {
            return LeaseSend::Unavailable;
        }
        match self.sender.try_send(frame) {
            Ok(()) => LeaseSend::Sent,
            Err(mpsc::error::TrySendError::Full(_)) => LeaseSend::Overflowed,
            Err(mpsc::error::TrySendError::Closed(_)) => LeaseSend::Unavailable,
        }
    }
}

impl Daemon {
    pub(super) fn close_overflowed(self: &Arc<Self>, owner: &str, lease_id: u64) -> Control {
        let daemon = Arc::clone(self);
        let owner = owner.to_owned();
        self.spawn_tracked(async move {
            daemon.handle_overflow(vec![(owner, lease_id)]).await;
        });
        Control::Close
    }

    pub(super) fn send_to_lease(
        self: &Arc<Self>,
        id: &str,
        lease_id: u64,
        frame: ServerFrame,
    ) -> LeaseSend {
        let state = self.lock_state();
        match state
            .leases
            .get(id)
            .filter(|lease| lease.lease_id == lease_id)
        {
            Some(lease) => lease.try_send(frame),
            None => LeaseSend::Gone,
        }
    }

    // Only this lease's session can add attempts. Check before touching the backend;
    // registration rechecks both per-lease and daemon-wide limits atomically under lock.
    pub(super) fn check_auto_connect_capacity(
        &self,
        owner: &str,
        lease_id: u64,
    ) -> Result<(), AutoConnectRegisterError> {
        let state = self.lock_state();
        let Some(lease) = state
            .leases
            .get(owner)
            .filter(|lease| lease.lease_id == lease_id)
        else {
            return Err(AutoConnectRegisterError::LeaseGone);
        };
        if lease.auto_connects.len() >= MAX_AUTO_CONNECTS_PER_LEASE {
            return Err(AutoConnectRegisterError::LimitReached);
        }
        if state.total_auto_connects() >= MAX_TOTAL_AUTO_CONNECTS {
            return Err(AutoConnectRegisterError::GlobalLimitReached);
        }
        Ok(())
    }

    pub(super) fn register_auto_connect(
        &self,
        owner: &str,
        lease_id: u64,
        operation: InFlightOperation,
    ) -> Result<u64, AutoConnectRegisterError> {
        let mut state = self.lock_state();
        let total = state.total_auto_connects();
        let Some(lease_count) = state
            .leases
            .get(owner)
            .filter(|lease| lease.lease_id == lease_id)
            .map(|lease| lease.auto_connects.len())
        else {
            return Err(AutoConnectRegisterError::LeaseGone);
        };
        if lease_count >= MAX_AUTO_CONNECTS_PER_LEASE {
            return Err(AutoConnectRegisterError::LimitReached);
        }
        if total >= MAX_TOTAL_AUTO_CONNECTS {
            return Err(AutoConnectRegisterError::GlobalLimitReached);
        }
        state.next_auto_connect_id += 1;
        let id = state.next_auto_connect_id;
        let lease = state
            .leases
            .get_mut(owner)
            .expect("lease verified present under state lock");
        lease.auto_connects.insert(id, operation);
        Ok(id)
    }

    pub(super) fn latest_auto_connect(
        &self,
        owner: &str,
        lease_id: u64,
        request_id: Option<&str>,
    ) -> Option<InFlightOperation> {
        let state = self.lock_state();
        state
            .leases
            .get(owner)
            .filter(|lease| lease.lease_id == lease_id)
            .and_then(|lease| {
                lease
                    .auto_connects
                    .iter()
                    .filter(|(_, op)| {
                        request_id.is_none() || op.request_id.as_deref() == request_id
                    })
                    .max_by_key(|(id, _)| *id)
            })
            .map(|(_, operation)| operation.clone())
    }

    pub(super) fn owns_connection(
        self: &Arc<Self>,
        owner: &str,
        lease_id: u64,
        connection: u64,
    ) -> bool {
        let state = self.lock_state();
        state
            .leases
            .get(owner)
            .filter(|lease| lease.lease_id == lease_id)
            .is_some_and(|lease| lease.connections.contains_key(&connection))
    }

    pub(super) fn owns_subscription(
        self: &Arc<Self>,
        owner: &str,
        lease_id: u64,
        subscription: u64,
    ) -> bool {
        let state = self.lock_state();
        state
            .leases
            .get(owner)
            .filter(|lease| lease.lease_id == lease_id)
            .and_then(|lease| lease.subscriptions.get(&subscription))
            .is_some_and(|entry| !entry.delivery.is_native_ended())
    }

    /// Retire the standing request and enqueue its terminal under the same lease lock,
    /// so another attempt cannot reuse the id before this frame is queued.
    pub(super) fn finish_connect(
        &self,
        owner: &str,
        lease_id: u64,
        auto_id: Option<u64>,
        connection: Option<u64>,
        frame: ServerFrame,
    ) -> LeaseSend {
        let mut state = self.lock_state();
        let Some(lease) = state
            .leases
            .get_mut(owner)
            .filter(|lease| lease.lease_id == lease_id)
        else {
            return LeaseSend::Gone;
        };
        if let Some(id) = auto_id {
            lease.auto_connects.remove(&id);
        }
        if let Some(connection) = connection {
            lease.connections.entry(connection).or_default();
        }
        lease.try_send(frame)
    }

    pub(super) async fn claim_link_change(
        &self,
        owner: &str,
        lease_id: u64,
        session_token: u64,
        connection: u64,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, String> {
        let missing = || format!("connection {connection} is not owned by this lease");
        let change = || {
            let state = self.lock_state();
            let lease = state.leases.get(owner).filter(|lease| {
                lease.lease_id == lease_id && lease.session_token == session_token
            })?;
            Some(Arc::clone(&lease.connections.get(&connection)?.change))
        };
        let lock = change().ok_or_else(missing)?;
        let claim = Arc::clone(&lock).lock_owned().await;
        if !change().is_some_and(|current| Arc::ptr_eq(&current, &lock)) {
            return Err(missing());
        }
        Ok(claim)
    }

    /// Claim the link and enqueue its one terminal under the same lease lock as `Hello`.
    pub(super) fn finish_connection_end(
        &self,
        owner: &str,
        lease_id: u64,
        connection: u64,
        frame: ServerFrame,
    ) -> LeaseSend {
        let mut state = self.lock_state();
        let Some(lease) = state
            .leases
            .get_mut(owner)
            .filter(|lease| lease.lease_id == lease_id)
        else {
            return LeaseSend::Gone;
        };
        if lease.connections.remove(&connection).is_none() {
            return LeaseSend::Gone;
        }
        lease
            .subscriptions
            .retain(|_, record| record.target.connection != connection);
        lease.try_send(frame)
    }

    pub(super) fn record_subscription_and_send(
        &self,
        owner: &str,
        lease_id: u64,
        subscription: u64,
        entry: LeaseSubscription,
        frame: ServerFrame,
    ) -> SubscriptionRecord {
        let mut state = self.lock_state();
        let Some(lease) = state
            .leases
            .get_mut(owner)
            .filter(|lease| lease.lease_id == lease_id)
        else {
            return SubscriptionRecord::Recorded(LeaseSend::Gone);
        };
        if !lease.connections.contains_key(&entry.target.connection) {
            return SubscriptionRecord::ConnectionClosed;
        }
        lease.subscriptions.insert(subscription, entry);
        SubscriptionRecord::Recorded(lease.try_send(frame))
    }

    pub(super) fn drop_subscription(
        self: &Arc<Self>,
        owner: &str,
        lease_id: u64,
        subscription: u64,
    ) {
        let mut state = self.lock_state();
        if let Some(lease) = state
            .leases
            .get_mut(owner)
            .filter(|lease| lease.lease_id == lease_id)
        {
            lease.subscriptions.remove(&subscription);
        }
    }

    /// Best-effort native cleanup after a lease is gone: cancel pending auto-connects, disable
    /// subscriptions (they need the link) first, then disconnect connections.
    pub(super) fn spawn_teardown(self: &Arc<Self>, teardown: Teardown) {
        if teardown.auto_connects.is_empty()
            && teardown.subscriptions.is_empty()
            && teardown.connections.is_empty()
        {
            return;
        }
        let daemon = Arc::clone(self);
        self.spawn_tracked(async move {
            for cancel in teardown.auto_connects {
                if let Err(error) = cancel.cancel().await {
                    daemon.log(
                        "teardown.auto_connect_cancel_error",
                        &format!("error={error}"),
                    );
                }
            }
            for (subscription, connection, session) in teardown.subscriptions {
                match daemon.bleng.begin_disable_notifications(
                    ConnectionId { value: connection },
                    GattSessionId { value: session },
                    SubscriptionId {
                        value: subscription,
                    },
                ) {
                    Ok(op) => {
                        if let Err(error) = op.wait(OPERATION_TIMEOUT_MS).await {
                            daemon.log(
                                "teardown.unsubscribe_error",
                                &format!("subscription={subscription} error={error}"),
                            );
                        }
                    }
                    Err(error) => {
                        daemon.log(
                            "teardown.unsubscribe_error",
                            &format!("subscription={subscription} error={error}"),
                        );
                    }
                }
            }
            for connection in teardown.connections {
                match daemon
                    .bleng
                    .begin_disconnect(ConnectionId { value: connection })
                {
                    Ok(op) => {
                        if let Err(error) = op.wait(OPERATION_TIMEOUT_MS).await {
                            daemon.log(
                                "teardown.disconnect_error",
                                &format!("connection={connection} error={error}"),
                            );
                        }
                    }
                    Err(error) => {
                        daemon.log(
                            "teardown.disconnect_error",
                            &format!("connection={connection} error={error}"),
                        );
                    }
                }
            }
        });
    }

    pub(super) fn release_now(
        self: &Arc<Self>,
        id: &str,
        session_token: u64,
    ) -> Option<ScanSessionId> {
        let (session, teardown, expired) = {
            let mut state = self.lock_state();
            let owned_by_session = state
                .leases
                .get(id)
                .is_some_and(|lease| lease.session_token == session_token);
            if !owned_by_session {
                return None;
            }
            state.remove_lease_locked(id)?
        };
        if expired {
            self.log(
                "client.expired",
                &format!(
                    "id={id} connections={} subscriptions={} scan={}",
                    teardown.connections.len(),
                    teardown.subscriptions.len(),
                    session.is_some()
                ),
            );
        } else {
            self.log("client.release", &format!("id={id}"));
        }
        self.spawn_teardown(teardown);
        session
    }

    /// Removes overflowed leases fail-closed: their connection is signalled to
    /// end and, if a removed lease owned the scan, that session is returned so the
    /// caller stops it on the native host before `ScanDone` is published.
    pub(super) fn evict(self: &Arc<Self>, ids: Vec<(String, u64)>) -> Vec<ScanSessionId> {
        let mut sessions = Vec::new();
        let mut teardowns = Vec::new();
        {
            let mut state = self.lock_state();
            for (id, lease_id) in ids {
                let matches_lease = state
                    .leases
                    .get(&id)
                    .is_some_and(|lease| lease.lease_id == lease_id);
                if !matches_lease {
                    continue;
                }
                if let Some((owned_session, teardown, _)) = state.remove_lease_locked(&id) {
                    if let Some(session) = owned_session {
                        sessions.push(session);
                    }
                    teardowns.push(teardown);
                }
            }
        }
        for teardown in teardowns {
            self.spawn_teardown(teardown);
        }
        sessions
    }

    pub(super) async fn handle_overflow(self: &Arc<Self>, overflowed: Vec<(String, u64)>) {
        let _ = self.handle_overflow_for_scan(overflowed, None).await;
    }

    /// Processes overflowed leases. When called from `run_scan` for `current_scan`, returns `true`
    /// if the scan's own owner was evicted instead of awaiting `stop_scan_and_wait(current_scan)`
    /// (which would wait on `run_scan` itself).
    pub(super) async fn handle_overflow_for_scan(
        self: &Arc<Self>,
        overflowed: Vec<(String, u64)>,
        current_scan: Option<ScanSessionId>,
    ) -> bool {
        if overflowed.is_empty() || self.is_shutting_down() {
            return false;
        }
        let mut stop_current = false;
        for session in self.evict(overflowed) {
            if current_scan == Some(session) {
                stop_current = true;
            } else {
                self.stop_scan_and_wait(session).await;
            }
        }
        stop_current
    }

    pub(super) fn begin_grace(self: &Arc<Self>, id: &str, lease_id: u64, session_token: u64) {
        {
            let mut state = self.lock_state();
            let Some(lease) = state.leases.get_mut(id).filter(|lease| {
                lease.lease_id == lease_id
                    && lease.session_token == session_token
                    && lease.connected()
            }) else {
                return;
            };
            lease.grace_since = Some(tokio::time::Instant::now());
        }
        self.grace_changed.notify_one();
        self.log(
            "client.grace",
            &format!("id={id} ms={}", self.options.grace.as_millis()),
        );
    }

    /// One timer for the bounded lease table, not one sleeping task per disconnect.
    /// Every wake re-reads the table. Reattaching replaces the globally unique session
    /// token, so even a reattach between selection and release is safe.
    pub(super) fn spawn_grace_reaper(self: &Arc<Self>) {
        let daemon = Arc::clone(self);
        self.spawn_tracked(async move {
            loop {
                let next = {
                    let state = daemon.lock_state();
                    state
                        .leases
                        .iter()
                        .filter_map(|(id, lease)| {
                            Some((lease.grace_since?, id, lease.session_token))
                        })
                        .min_by_key(|(since, _, _)| *since)
                        .map(|(since, id, token)| (since, id.clone(), token))
                };
                let Some((since, id, token)) = next else {
                    daemon.grace_changed.notified().await;
                    continue;
                };
                let remaining = daemon.options.grace.saturating_sub(since.elapsed());
                if !remaining.is_zero() {
                    // Every window has the same length; a new one cannot expire earlier.
                    tokio::time::sleep(remaining).await;
                    continue;
                }
                let session = daemon.release_now(&id, token);
                if let Some(session) = session
                    && !daemon.is_shutting_down()
                {
                    let worker = Arc::clone(&daemon);
                    daemon.spawn_tracked(async move {
                        worker.stop_scan_and_wait(session).await;
                    });
                }
            }
        });
    }
}
