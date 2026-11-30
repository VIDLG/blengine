//! Lease bookkeeping: what a client owns, how it is told, and how it is torn down.
//!
//! A lease holds connections and subscriptions (per client), and the daemon holds the
//! bounded queue that carries frames to it. Eviction is fail-closed: an overflowing client
//! loses its session, and native cleanup is best effort afterwards.

use super::*;

impl Daemon {
    pub(super) fn send_to_lease(self: &Arc<Self>, id: &str, frame: ServerFrame) -> LeaseSend {
        let state = self.state.lock().unwrap();
        match state.leases.get(id) {
            Some(lease) => match lease.sender.try_send(frame) {
                Ok(()) => LeaseSend::Sent,
                Err(mpsc::error::TrySendError::Full(_)) => LeaseSend::Overflowed,
                Err(mpsc::error::TrySendError::Closed(_)) => LeaseSend::Unavailable,
            },
            None => LeaseSend::Gone,
        }
    }

    /// Forwards one subscription's values to its owning lease. Values are delivered
    /// only to that lease (a subscription is per-client), unlike scan's fan-out.
    pub(super) fn spawn_notification_pump(
        self: &Arc<Self>,
        owner: String,
        connection: u64,
        session: u64,
        characteristic: u64,
        subscription: u64,
        delivery: Arc<NotificationDelivery>,
    ) {
        let daemon = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                match delivery.next_event().await {
                    Ok(NotificationEvent::Value { value }) => {
                        let frame = ServerFrame::Notification {
                            connection: connection.to_string(),
                            session: session.to_string(),
                            characteristic: characteristic.to_string(),
                            value: base64_encode(&value),
                        };
                        match daemon.send_to_lease(&owner, frame) {
                            LeaseSend::Sent | LeaseSend::Unavailable => {}
                            LeaseSend::Overflowed => {
                                daemon.evict(vec![owner.clone()]);
                                return;
                            }
                            LeaseSend::Gone => return,
                        }
                    }
                    Ok(NotificationEvent::Ended(end)) => {
                        let frame = ServerFrame::NotificationEnded {
                            subscription: subscription.to_string(),
                            reason: notification_end_reason(end.reason),
                        };
                        let _ = daemon.send_to_lease(&owner, frame);
                        return;
                    }
                    Err(_) => return,
                }
            }
        });
    }

    pub(super) fn record_connection(self: &Arc<Self>, owner: &str, connection: u64) {
        let mut state = self.state.lock().unwrap();
        if let Some(lease) = state.leases.get_mut(owner) {
            lease.connections.insert(connection);
        }
    }

    pub(super) fn drop_connection(self: &Arc<Self>, owner: &str, connection: u64) {
        let mut state = self.state.lock().unwrap();
        if let Some(lease) = state.leases.get_mut(owner) {
            lease.connections.remove(&connection);
            lease
                .subscriptions
                .retain(|_, record| record.connection != connection);
        }
    }

    pub(super) fn record_subscription(
        self: &Arc<Self>,
        owner: &str,
        subscription: u64,
        connection: u64,
        session: u64,
        characteristic: u64,
    ) {
        let mut state = self.state.lock().unwrap();
        if let Some(lease) = state.leases.get_mut(owner) {
            lease.subscriptions.insert(
                subscription,
                SubscriptionRecord {
                    connection,
                    session,
                    characteristic,
                },
            );
        }
    }

    pub(super) fn drop_subscription(self: &Arc<Self>, owner: &str, subscription: u64) {
        let mut state = self.state.lock().unwrap();
        if let Some(lease) = state.leases.get_mut(owner) {
            lease.subscriptions.remove(&subscription);
        }
    }

    /// Watches one connection's retained end. A passive end is pushed to the owning
    /// lease; an operator-requested end was already acknowledged by the command.
    pub(super) fn spawn_connection_watcher(
        self: &Arc<Self>,
        owner: String,
        connection: u64,
        lane: Arc<ConnectionLane>,
    ) {
        let daemon = Arc::clone(self);
        tokio::spawn(async move {
            let end = match lane.next_end().await {
                Ok(end) => end,
                Err(_) => return,
            };
            let present = {
                let mut state = daemon.state.lock().unwrap();
                match state.leases.get_mut(&owner) {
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
            if present && !matches!(end.by, ConnectionEndBy::Operator) {
                let frame = ServerFrame::ConnectionEnded {
                    connection: connection.to_string(),
                    by: connection_end_by(end.by),
                    message: end.error.map(|error| error.to_string()),
                };
                let _ = daemon.send_to_lease(&owner, frame);
            }
        });
    }

    /// Best-effort native cleanup after a lease is gone: disable subscriptions
    /// (they need the link) first, then disconnect connections.
    pub(super) fn spawn_teardown(self: &Arc<Self>, teardown: Teardown) {
        let daemon = Arc::clone(self);
        tokio::spawn(async move {
            for (subscription, connection, session) in teardown.subscriptions {
                let host = daemon.host.lock().await;
                let _ = host
                    .disable_notifications(connection, session, subscription, OPERATION_TIMEOUT_MS)
                    .await;
            }
            for connection in teardown.connections {
                let host = daemon.host.lock().await;
                let _ = host.disconnect(connection, OPERATION_TIMEOUT_MS).await;
            }
        });
    }

    pub(super) fn release_now(self: &Arc<Self>, id: &str) -> Option<ScanSessionId> {
        self.log("client.release", &format!("id={id}"));
        let (session, teardown) = {
            let mut state = self.state.lock().unwrap();
            let lease = state.leases.remove(id)?;
            let session = if state
                .scan
                .as_ref()
                .map(|active| active.owner == id)
                .unwrap_or(false)
            {
                state.scan.take().map(|active| active.session)
            } else {
                None
            };
            let teardown = Teardown {
                connections: lease.connections.into_iter().collect(),
                subscriptions: lease
                    .subscriptions
                    .into_iter()
                    .map(|(subscription, record)| (subscription, record.connection, record.session))
                    .collect(),
            };
            (session, teardown)
        };
        self.spawn_teardown(teardown);
        session
    }

    pub(super) fn begin_grace(self: &Arc<Self>, id: &str) {
        self.log(
            "client.grace",
            &format!("id={id} ms={}", self.options.grace.as_millis()),
        );
        let generation = {
            let mut state = self.state.lock().unwrap();
            let Some(lease) = state.leases.get_mut(id) else {
                return;
            };
            lease.connected = false;
            lease.generation += 1;
            lease.generation
        };

        let daemon = Arc::clone(self);
        let id = id.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(daemon.options.grace).await;
            let (session, teardown) = {
                let mut state = daemon.state.lock().unwrap();
                let expired = matches!(
                    state.leases.get(&id),
                    Some(lease) if !lease.connected && lease.generation == generation
                );
                if !expired {
                    return;
                }
                let Some(lease) = state.leases.remove(&id) else {
                    return;
                };
                let session = if state
                    .scan
                    .as_ref()
                    .map(|active| active.owner == id)
                    .unwrap_or(false)
                {
                    state.scan.take().map(|active| active.session)
                } else {
                    None
                };
                let teardown = Teardown {
                    connections: lease.connections.into_iter().collect(),
                    subscriptions: lease
                        .subscriptions
                        .into_iter()
                        .map(|(subscription, record)| {
                            (subscription, record.connection, record.session)
                        })
                        .collect(),
                };
                (session, teardown)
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
                let overflowed = daemon.finish_scan(session);
                daemon.evict(overflowed);
            }
        });
    }
}
