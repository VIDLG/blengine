//! Foreground waits belong to the carrier; standing connects belong to the lease.

use super::*;
use leases::AutoConnectRegisterError;

impl SessionContext<'_> {
    pub(super) async fn connect(
        &self,
        peripheral: &str,
        standing: bool,
        timeout_ms: Option<u32>,
        request_id: Option<String>,
    ) -> Result<Control, RequestError> {
        let peripheral = PeripheralId {
            value: parse_id("peripheral", peripheral)?,
        };
        let default = if standing {
            AUTO_CONNECT_TIMEOUT_MS
        } else {
            OPERATION_TIMEOUT_MS
        };
        let timeout_ms = resolve_timeout(timeout_ms, default)?;
        let daemon = self.daemon;
        let owner = self.current.as_str();
        let lease_id = *self.lease_id;
        if standing {
            match daemon.check_auto_connect_capacity(owner, lease_id) {
                Ok(()) => {}
                Err(AutoConnectRegisterError::LeaseGone) => return Ok(Control::Close),
                Err(AutoConnectRegisterError::LimitReached) => {
                    return Err(format!(
                        "at most {MAX_AUTO_CONNECTS_PER_LEASE} concurrent auto-connects per lease"
                    )
                    .into());
                }
                Err(AutoConnectRegisterError::GlobalLimitReached) => {
                    return Err(format!(
                        "at most {MAX_TOTAL_AUTO_CONNECTS} concurrent auto-connects across all leases"
                    )
                    .into());
                }
            }
        }
        let handoff = daemon.bleng.begin_connect_lane(peripheral, standing)?;
        let operation = handoff.operation;
        let lane = handoff.lane;
        if standing {
            let pending = InFlightOperation {
                cancel: operation.cancel_handle(),
                request_id: request_id.clone(),
            };
            let auto_id = match daemon.register_auto_connect(owner, lease_id, pending) {
                Ok(auto_id) => auto_id,
                Err(AutoConnectRegisterError::LeaseGone) => {
                    daemon.reap_auto_connect(operation);
                    return Ok(Control::Close);
                }
                Err(AutoConnectRegisterError::LimitReached) => {
                    daemon.reap_auto_connect(operation);
                    return Err(format!(
                        "at most {MAX_AUTO_CONNECTS_PER_LEASE} concurrent auto-connects per lease"
                    )
                    .into());
                }
                Err(AutoConnectRegisterError::GlobalLimitReached) => {
                    daemon.reap_auto_connect(operation);
                    return Err(format!(
                        "at most {MAX_TOTAL_AUTO_CONNECTS} concurrent auto-connects across all leases"
                    )
                    .into());
                }
            };
            let owner = owner.to_owned();
            let worker = Arc::clone(daemon);
            daemon.spawn_tracked(async move {
                match operation.wait(timeout_ms).await {
                    Ok(connection) => {
                        worker.publish_connection(
                            &owner,
                            lease_id,
                            Some(auto_id),
                            request_id,
                            connection,
                            lane,
                        );
                    }
                    Err(error) => {
                        if matches!(error, BlengError::Timeout) {
                            worker.reap_auto_connect(operation);
                        }
                        worker.log(
                            "connect.failed",
                            &format!("id={owner} auto_connect=true error={error}"),
                        );
                        let frame = ServerFrame::error(ErrorCategory::Host, error.into())
                            .with_connect_id(request_id);
                        if matches!(
                            worker.finish_connect(&owner, lease_id, Some(auto_id), None, frame),
                            LeaseSend::Overflowed
                        ) {
                            worker.handle_overflow(vec![(owner, lease_id)]).await;
                        }
                    }
                }
            });
            return Ok(Control::Continue);
        }

        let connection = daemon
            .wait_operation_with_reaper(
                self.slot,
                operation,
                request_id.clone(),
                timeout_ms,
                |daemon, connection| async move {
                    daemon.reap_connection(connection);
                },
            )
            .await
            .inspect_err(|error| {
                daemon.log("connect.failed", &format!("id={owner} error={error}"))
            })?;
        Ok(daemon.publish_connection(owner, lease_id, None, request_id, connection, lane))
    }

    pub(super) async fn disconnect(
        &self,
        connection: ConnectionId,
        timeout_ms: u64,
    ) -> Result<Control, RequestError> {
        let id = connection.value;
        let owner = self.current.as_str();
        let lease_id = *self.lease_id;
        // Only a successful wait earns `Disconnected`. An error, timeout or dropped
        // dispatch releases this link's watcher without consuming its retained end.
        let claim = self
            .daemon
            .claim_link_change(owner, lease_id, self.session_token, id)
            .await?;
        self.slot
            .wait(
                self.daemon,
                self.daemon.bleng.begin_disconnect(connection),
                timeout_ms,
            )
            .await
            .inspect_err(|error| {
                self.daemon.log(
                    "disconnect.failed",
                    &format!("id={owner} connection={id} error={error}"),
                );
            })?;
        self.daemon
            .log("disconnect", &format!("id={owner} connection={id}"));
        let frame = ServerFrame::Disconnected {
            connection: id.to_string(),
        };
        let sent = self
            .daemon
            .finish_connection_end(owner, lease_id, id, frame.clone());
        drop(claim);
        match sent {
            // Foreground replies wait for queue capacity just like the other commands.
            LeaseSend::Overflowed => send_frame(self.tx, &frame).await,
            LeaseSend::Gone => return Ok(Control::Close),
            LeaseSend::Sent | LeaseSend::Unavailable => {}
        }
        Ok(Control::Continue)
    }
}

impl Daemon {
    fn reap_connection(self: &Arc<Self>, connection: ConnectionId) {
        self.spawn_teardown(Teardown {
            connections: vec![connection.value],
            ..Default::default()
        });
    }

    fn reap_auto_connect(self: &Arc<Self>, operation: Arc<bleng::ConnectOperation>) {
        let daemon = Arc::clone(self);
        self.spawn_tracked(async move {
            if let Some(connection) = daemon.settle_orphan(&operation, OPERATION_TIMEOUT_MS).await {
                daemon.reap_connection(connection);
            }
        });
    }

    fn publish_connection(
        self: &Arc<Self>,
        owner: &str,
        lease_id: u64,
        auto_id: Option<u64>,
        request_id: Option<String>,
        connection: ConnectionId,
        lane: Arc<ConnectionLane>,
    ) -> Control {
        let id = connection.value;
        let frame = ServerFrame::Connected {
            request_id,
            connection: id.to_string(),
        };
        match self.finish_connect(owner, lease_id, auto_id, Some(id), frame) {
            LeaseSend::Sent | LeaseSend::Unavailable => {
                self.log(
                    "connect",
                    &format!(
                        "id={owner} connection={id} auto_connect={}",
                        auto_id.is_some()
                    ),
                );
                self.spawn_connection_watcher(owner.to_owned(), lease_id, id, lane);
                Control::Continue
            }
            LeaseSend::Overflowed => self.close_overflowed(owner, lease_id),
            LeaseSend::Gone => {
                self.reap_connection(connection);
                Control::Close
            }
        }
    }

    /// `Requested` describes intent. Only removal by the successful foreground
    /// disconnect proves the lease has already been told about this end.
    pub(super) fn spawn_connection_watcher(
        self: &Arc<Self>,
        owner: String,
        lease_id: u64,
        connection: u64,
        lane: Arc<ConnectionLane>,
    ) {
        let daemon = Arc::clone(self);
        self.spawn_tracked(async move {
            let (lock, mut gatt) = {
                let state = daemon.lock_state();
                let Some(link) = state.leases.get(&owner)
                    .filter(|lease| lease.lease_id == lease_id)
                    .and_then(|lease| lease.connections.get(&connection)) else {
                    return;
                };
                (Arc::clone(&link.change), link.gatt.subscribe())
            };
            // The lease owns the sender. Replacing a session replaces the wait, and
            // losing the lease stops this task even if native teardown never replies.
            let end = lane.next_end();
            tokio::pin!(end);
            let end = loop {
                let current = gatt.borrow_and_update().clone();
                tokio::select! {
                    biased;
                    end = &mut end => break end,
                    changed = gatt.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                    (session, _claim) = async {
                        let Some((session, validity)) = current else {
                            return std::future::pending().await;
                        };
                        validity.invalidated().await;
                        (session, lock.lock().await)
                    } => {
                        if !lane.is_connected() {
                            break end.await;
                        }
                        if matches!(daemon.invalidate_gatt(&owner, lease_id, connection, session), LeaseSend::Overflowed) {
                            daemon.close_overflowed(&owner, lease_id);
                            return;
                        }
                    }
                }
            };
            let claim = lock.lock().await;
            match end {
                Ok(end) => {
                    let frame = ServerFrame::ConnectionEnded {
                        connection: connection.to_string(),
                        reason: end.reason,
                        message: end.error.map(|error| error.to_string()),
                    };
                    let sent = daemon.finish_connection_end(&owner, lease_id, connection, frame);
                    drop(claim);
                    if matches!(sent, LeaseSend::Overflowed) {
                        daemon.handle_overflow(vec![(owner, lease_id)]).await;
                    }
                }
                Err(error) => {
                    // An unavailable lane proves no link end. Keep the link in the
                    // teardown inventory and close only its still-owning lease.
                    if daemon.is_shutting_down() || !daemon.owns_connection(&owner, lease_id, connection) {
                        return;
                    }
                    tracing::warn!(target: "bleng_server", lease_id, connection, ?error, "lost connection observation");
                    let scans = daemon.evict(vec![(owner, lease_id)]);
                    drop(claim);
                    for scan in scans {
                        daemon.stop_scan_and_wait(scan).await;
                    }
                }
            }
        });
    }
}
