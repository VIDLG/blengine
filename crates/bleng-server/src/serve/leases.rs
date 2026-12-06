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

impl Daemon {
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
            Some(lease) if !lease.connected || !lease.hello_completed => LeaseSend::Unavailable,
            Some(lease) => match lease.sender.try_send(frame) {
                Ok(()) => LeaseSend::Sent,
                Err(mpsc::error::TrySendError::Full(_)) => LeaseSend::Overflowed,
                Err(mpsc::error::TrySendError::Closed(_)) => LeaseSend::Unavailable,
            },
            None => LeaseSend::Gone,
        }
    }

    pub(super) fn register_auto_connect(
        &self,
        owner: &str,
        lease_id: u64,
        cancel: CancelHandle,
    ) -> Result<u64, AutoConnectRegisterError> {
        let mut state = self.lock_state();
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
        state.next_auto_connect_id += 1;
        let id = state.next_auto_connect_id;
        let lease = state
            .leases
            .get_mut(owner)
            .expect("lease verified present under lock");
        lease.auto_connects.insert(id, cancel);
        Ok(id)
    }

    pub(super) fn remove_auto_connect(&self, owner: &str, lease_id: u64, id: u64) {
        let mut state = self.lock_state();
        if let Some(lease) = state
            .leases
            .get_mut(owner)
            .filter(|lease| lease.lease_id == lease_id)
        {
            lease.auto_connects.remove(&id);
        }
    }

    pub(super) fn latest_auto_connect(&self, owner: &str, lease_id: u64) -> Option<CancelHandle> {
        let state = self.lock_state();
        state
            .leases
            .get(owner)
            .filter(|lease| lease.lease_id == lease_id)
            .and_then(|lease| lease.auto_connects.iter().max_by_key(|(id, _)| *id))
            .map(|(_, handle)| handle.clone())
    }

    /// Forwards one subscription's values to its owning lease. Values are delivered
    /// only to that lease (a subscription is per-client), unlike scan's fan-out.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_notification_pump(
        self: &Arc<Self>,
        owner: String,
        lease_id: u64,
        connection: u64,
        session: u64,
        characteristic: u64,
        subscription: u64,
        delivery: Arc<NotificationDelivery>,
    ) {
        let daemon = Arc::clone(self);
        self.spawn_tracked(async move {
            loop {
                match delivery.next_event().await {
                    Ok(NotificationEvent::Value { value }) => {
                        let frame = ServerFrame::Notification {
                            connection: connection.to_string(),
                            session: session.to_string(),
                            characteristic: characteristic.to_string(),
                            value: base64_encode(&value),
                        };
                        match daemon.send_to_lease(&owner, lease_id, frame) {
                            LeaseSend::Sent | LeaseSend::Unavailable => {}
                            LeaseSend::Overflowed => {
                                daemon
                                    .handle_overflow(vec![(owner.clone(), lease_id)])
                                    .await;
                                return;
                            }
                            LeaseSend::Gone => return,
                        }
                    }
                    Ok(NotificationEvent::Ended(end)) => {
                        daemon.drop_subscription(&owner, lease_id, subscription);
                        let frame = ServerFrame::NotificationEnded {
                            subscription: subscription.to_string(),
                            reason: end.reason,
                        };
                        if matches!(
                            daemon.send_to_lease(&owner, lease_id, frame),
                            LeaseSend::Overflowed
                        ) {
                            daemon
                                .handle_overflow(vec![(owner.clone(), lease_id)])
                                .await;
                        }
                        return;
                    }
                    Err(_) => {
                        daemon.drop_subscription(&owner, lease_id, subscription);
                        daemon
                            .handle_overflow(vec![(owner.clone(), lease_id)])
                            .await;
                        return;
                    }
                }
            }
        });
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
            .is_some_and(|lease| lease.connections.contains(&connection))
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
            .is_some_and(|lease| lease.subscriptions.contains_key(&subscription))
    }

    pub(super) fn record_connection_and_send(
        self: &Arc<Self>,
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
        lease.connections.insert(connection);
        if !lease.connected || !lease.hello_completed {
            return LeaseSend::Unavailable;
        }
        match lease.sender.try_send(frame) {
            Ok(()) => LeaseSend::Sent,
            Err(mpsc::error::TrySendError::Full(_)) => LeaseSend::Overflowed,
            Err(mpsc::error::TrySendError::Closed(_)) => LeaseSend::Unavailable,
        }
    }

    pub(super) fn drop_connection(self: &Arc<Self>, owner: &str, lease_id: u64, connection: u64) {
        let mut state = self.lock_state();
        if let Some(lease) = state
            .leases
            .get_mut(owner)
            .filter(|lease| lease.lease_id == lease_id)
        {
            lease.connections.remove(&connection);
            lease
                .subscriptions
                .retain(|_, record| record.connection != connection);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_subscription_and_send(
        self: &Arc<Self>,
        owner: &str,
        lease_id: u64,
        subscription: u64,
        connection: u64,
        session: u64,
        characteristic: u64,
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
        lease.subscriptions.insert(
            subscription,
            SubscriptionRecord {
                connection,
                session,
                characteristic,
            },
        );
        if !lease.connected || !lease.hello_completed {
            return LeaseSend::Unavailable;
        }
        match lease.sender.try_send(frame) {
            Ok(()) => LeaseSend::Sent,
            Err(mpsc::error::TrySendError::Full(_)) => LeaseSend::Overflowed,
            Err(mpsc::error::TrySendError::Closed(_)) => LeaseSend::Unavailable,
        }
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

    /// Watches one connection's retained end. A passive end is pushed to the owning
    /// lease; an operator-requested end was already acknowledged by the command.
    pub(super) fn spawn_connection_watcher(
        self: &Arc<Self>,
        owner: String,
        lease_id: u64,
        connection: u64,
        lane: Arc<ConnectionLane>,
    ) {
        let daemon = Arc::clone(self);
        self.spawn_tracked(async move {
            let end = match lane.next_end().await {
                Ok(end) => end,
                Err(_) => return,
            };
            let present = {
                let mut state = daemon.lock_state();
                match state
                    .leases
                    .get_mut(&owner)
                    .filter(|lease| lease.lease_id == lease_id)
                {
                    Some(lease) => {
                        let present = lease.connections.remove(&connection);
                        lease
                            .subscriptions
                            .retain(|_, record| record.connection != connection);
                        present
                    }
                    None => false,
                }
            };
            // Two independent reasons not to report this end: the lease stopped tracking the
            // connection before it submitted the disconnect (so `present` is false), and the end
            // itself is attributed to the operator this capability *is*, whose `disconnected`
            // answer already reached the client. Either alone would do; both keep a future caller
            // that forgets the first from producing a second frame for one end.
            if present && !matches!(end.reason, ConnectionEndReason::Requested) {
                let frame = ServerFrame::ConnectionEnded {
                    connection: connection.to_string(),
                    reason: end.reason,
                    message: end.error.map(|error| error.to_string()),
                };
                if matches!(
                    daemon.send_to_lease(&owner, lease_id, frame),
                    LeaseSend::Overflowed
                ) {
                    daemon
                        .handle_overflow(vec![(owner.clone(), lease_id)])
                        .await;
                }
            }
        });
    }

    /// Best-effort native cleanup after a lease is gone: cancel pending auto-connects, disable
    /// subscriptions (they need the link) first, then disconnect connections.
    pub(super) fn spawn_teardown(self: &Arc<Self>, teardown: Teardown) {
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
        let (session, overflowed, teardown) = {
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
            let teardown = Teardown {
                connections: lease.connections.into_iter().collect(),
                subscriptions: lease
                    .subscriptions
                    .into_iter()
                    .map(|(subscription, record)| (subscription, record.connection, record.session))
                    .collect(),
                auto_connects: lease.auto_connects.into_values().collect(),
            };
            (owned_session, overflowed, teardown)
        };
        self.log("client.release", &format!("id={id}"));
        self.spawn_teardown(teardown);
        (session, overflowed)
    }

    pub(super) fn begin_grace(self: &Arc<Self>, id: &str, lease_id: u64, session_token: u64) {
        let generation =
            {
                let mut state = self.lock_state();
                let Some(lease) = state.leases.get_mut(id).filter(|lease| {
                    lease.lease_id == lease_id && lease.session_token == session_token
                }) else {
                    return;
                };
                lease.connected = false;
                lease.grace_since = Some(tokio::time::Instant::now());
                lease.generation += 1;
                lease.generation
            };
        self.log(
            "client.grace",
            &format!("id={id} ms={}", self.options.grace.as_millis()),
        );

        let daemon = Arc::clone(self);
        let id = id.to_owned();
        self.spawn_tracked(async move {
            tokio::time::sleep(daemon.options.grace).await;
            let (session, overflowed, teardown) = {
                let mut state = daemon.lock_state();
                let expired = matches!(
                    state.leases.get(&id),
                    Some(lease)
                        if lease.lease_id == lease_id
                            && !lease.connected
                            && lease.generation == generation
                );
                if !expired {
                    return;
                }
                let Some(lease) = state.leases.remove(&id) else {
                    return;
                };
                let owned_session = state
                    .scan
                    .as_ref()
                    .filter(|active| active.owner_lease_id == lease.lease_id)
                    .map(|active| active.session);
                let overflowed = owned_session
                    .map(|session| Self::complete_scan_locked(&mut state, session))
                    .unwrap_or_default();
                let teardown = Teardown {
                    connections: lease.connections.into_iter().collect(),
                    subscriptions: lease
                        .subscriptions
                        .into_iter()
                        .map(|(subscription, record)| {
                            (subscription, record.connection, record.session)
                        })
                        .collect(),
                    auto_connects: lease.auto_connects.into_values().collect(),
                };
                (owned_session, overflowed, teardown)
            };
            daemon.log(
                "client.expired",
                &format!(
                    "id={id} connections={} subscriptions={} scan={}",
                    teardown.connections.len(),
                    teardown.subscriptions.len(),
                    session.is_some()
                ),
            );
            daemon.spawn_teardown(teardown);
            if let Some(session) = session {
                daemon.stop_scan_best_effort(session).await;
            }
            daemon.handle_overflow(overflowed).await;
        });
    }
}
