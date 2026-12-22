//! Lease bookkeeping: what a client owns, how it is told, and how it is torn down.
//!
//! A lease holds connections and subscriptions (per client), and the daemon holds the
//! bounded queue that carries frames to it. Eviction is fail-closed: an overflowing client
//! loses its session, and native cleanup is best effort afterwards.

use super::*;

pub(super) enum AutoConnectRegisterError {
    LeaseGone,
    LimitReached,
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
    // concurrent completions can only free capacity, and registration rechecks identity.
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
        Ok(())
    }

    pub(super) fn register_auto_connect(
        &self,
        owner: &str,
        lease_id: u64,
        operation: InFlightOperation,
    ) -> Option<u64> {
        let mut state = self.lock_state();
        state.next_auto_connect_id += 1;
        let id = state.next_auto_connect_id;
        let lease = state
            .leases
            .get_mut(owner)
            .filter(|lease| lease.lease_id == lease_id)?;
        lease.auto_connects.insert(id, operation);
        Some(id)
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
                let _ = cancel.cancel().await;
            }
            for (subscription, connection, session) in teardown.subscriptions {
                if let Ok(op) = daemon.bleng.begin_disable_notifications(
                    ConnectionId { value: connection },
                    GattSessionId { value: session },
                    SubscriptionId {
                        value: subscription,
                    },
                ) {
                    let _ = op.wait(OPERATION_TIMEOUT_MS).await;
                }
            }
            for connection in teardown.connections {
                if let Ok(op) = daemon
                    .bleng
                    .begin_disconnect(ConnectionId { value: connection })
                {
                    let _ = op.wait(OPERATION_TIMEOUT_MS).await;
                }
            }
        });
    }

    pub(super) fn release_now(
        self: &Arc<Self>,
        id: &str,
        session_token: u64,
    ) -> (Option<ScanSessionId>, Vec<(String, u64)>) {
        let (session, overflowed, teardown, expired) = {
            let mut state = self.lock_state();
            let owned_by_session = state
                .leases
                .get(id)
                .is_some_and(|lease| lease.session_token == session_token);
            if !owned_by_session {
                return (None, Vec::new());
            }
            let Some(lease) = state.leases.remove(id) else {
                return (None, Vec::new());
            };
            let owned_session = state
                .scan
                .as_ref()
                .filter(|active| active.owner_lease_id == lease.lease_id)
                .map(|active| active.session);
            let overflowed = owned_session
                .map(|session| Self::complete_scan_locked(&mut state, session))
                .unwrap_or_default();
            let expired = !lease.connected();
            let teardown = Teardown::from(lease);
            (owned_session, overflowed, teardown, expired)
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
        (session, overflowed)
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
                let (session, overflowed) = daemon.release_now(&id, token);
                if session.is_some() || !overflowed.is_empty() {
                    let worker = Arc::clone(&daemon);
                    daemon.spawn_tracked(async move {
                        if let Some(session) = session {
                            worker.stop_scan_best_effort(session).await;
                        }
                        worker.handle_overflow(overflowed).await;
                    });
                }
            }
        });
    }
}
