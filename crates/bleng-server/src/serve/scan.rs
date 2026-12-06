//! Scanning: start, watch, stop, broadcast, and the failure paths around them.
//!
//! One scan is owned by one lease and observed by the others; the backend sees a single
//! scan. Overflow and grace expiry stop the owner's scan instead of letting two run.

use super::*;

impl Daemon {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn scan_start(
        self: &Arc<Self>,
        slot: &OperationSlot,
        current: &str,
        lease_id: u64,
        session_token: u64,
        tx: &mpsc::Sender<ServerFrame>,
        millis: Option<u64>,
        options: ScanOptions,
    ) -> Control {
        if let Some(ms) = millis
            && (ms == 0 || ms > MAX_SCAN_MILLIS)
        {
            send_request_error(
                tx,
                format!("scan millis must be between 1 and {MAX_SCAN_MILLIS}"),
            )
            .await;
            return Control::Continue;
        }
        let busy = {
            let state = self.lock_state();
            state.scan.as_ref().map(|active| active.owner_label.clone())
        };
        if let Some(owner) = busy {
            self.log("scan.busy", &format!("id={current} owner={owner}"));
            send_frame(tx, &ServerFrame::Busy { owner }).await;
            return Control::Continue;
        }

        let filter_count = filter_predicate_count(&options);
        let handoff = match self.bleng.begin_scan_lane(options) {
            Ok(handoff) => handoff,
            Err(error) => {
                send_host_error(tx, error).await;
                return Control::Continue;
            }
        };
        let started = self
            .wait_operation_with_reaper(
                slot,
                Arc::clone(&handoff.operation),
                OPERATION_TIMEOUT_MS,
                |daemon, session| async move {
                    daemon.stop_scan_best_effort(session).await;
                },
            )
            .await;
        let session = match started {
            Ok(session) => session,
            Err(error) => {
                send_host_error(tx, error).await;
                return Control::Continue;
            }
        };

        enum StartOutcome {
            Won,
            WonOverflowed,
            WonClosed,
            Lost(String),
            LeaseGone,
        }
        let outcome =
            {
                let mut state = self.lock_state();
                if let Some(active) = &state.scan {
                    StartOutcome::Lost(active.owner_label.clone())
                } else if let Some(lease) = state.leases.get_mut(current).filter(|lease| {
                    lease.lease_id == lease_id && lease.session_token == session_token
                }) {
                    let frame = ServerFrame::ScanStarted {
                        session: session.value.to_string(),
                    };
                    match lease.sender.try_send(frame) {
                        Ok(()) => {
                            let owner_label = lease.public_label();
                            lease.observing = true;
                            lease.owner = true;
                            state.scan = Some(ActiveScan {
                                session,
                                owner: current.to_owned(),
                                owner_lease_id: lease_id,
                                owner_label,
                            });
                            StartOutcome::Won
                        }
                        Err(mpsc::error::TrySendError::Full(_)) => StartOutcome::WonOverflowed,
                        Err(mpsc::error::TrySendError::Closed(_)) => StartOutcome::WonClosed,
                    }
                } else {
                    StartOutcome::LeaseGone
                }
            };

        match outcome {
            StartOutcome::LeaseGone | StartOutcome::WonClosed => {
                // This lease was evicted, replaced, or its writer closed while `begin_scan_lane`
                // waited; stop the physical scan in a tracked task so dropping `dispatch` cannot
                // abandon cleanup.
                let daemon = Arc::clone(self);
                self.spawn_tracked(async move {
                    daemon.stop_scan_best_effort(session).await;
                });
                return Control::Close;
            }
            StartOutcome::WonOverflowed => {
                let daemon = Arc::clone(self);
                let owner = current.to_owned();
                self.spawn_tracked(async move {
                    daemon.stop_scan_best_effort(session).await;
                    daemon.handle_overflow(vec![(owner, lease_id)]).await;
                });
                return Control::Close;
            }
            StartOutcome::Lost(owner) => {
                // Another client won the race; stop the scan we just started before awaiting
                // `Busy` delivery so dropping `dispatch` cannot orphan the physical scan.
                let daemon = Arc::clone(self);
                self.spawn_tracked(async move {
                    daemon.stop_scan_best_effort(session).await;
                });
                send_frame(tx, &ServerFrame::Busy { owner }).await;
            }
            StartOutcome::Won => {
                self.log(
                    "scan.start",
                    &format!(
                        "id={current} session={} window_ms={millis:?} filters={filter_count}",
                        session.value
                    ),
                );
                let daemon = Arc::clone(self);
                self.spawn_tracked(async move {
                    daemon.run_scan(handoff, session, millis).await;
                });
            }
        }
        Control::Continue
    }

    pub(super) async fn scan_watch(
        self: &Arc<Self>,
        current: &str,
        lease_id: u64,
        tx: &mpsc::Sender<ServerFrame>,
    ) -> Control {
        let session = {
            let mut state = self.lock_state();
            match &state.scan {
                Some(active) => {
                    let session = active.session;
                    if let Some(lease) = state
                        .leases
                        .get_mut(current)
                        .filter(|lease| lease.lease_id == lease_id)
                    {
                        lease.observing = true;
                    }
                    Some(session)
                }
                None => None,
            }
        };
        match session {
            Some(session) => {
                send_frame(
                    tx,
                    &ServerFrame::Watching {
                        session: session.value.to_string(),
                    },
                )
                .await
            }
            None => {
                send_request_error(tx, "no active scan").await;
            }
        }
        Control::Continue
    }

    pub(super) async fn scan_stop(
        self: &Arc<Self>,
        slot: &OperationSlot,
        current: &str,
        lease_id: u64,
        tx: &mpsc::Sender<ServerFrame>,
    ) -> Control {
        enum Outcome {
            Stop(ScanSessionId),
            NotOwner,
            Idle,
        }
        let outcome = {
            let state = self.lock_state();
            match &state.scan {
                Some(active) if active.owner == current && active.owner_lease_id == lease_id => {
                    Outcome::Stop(active.session)
                }
                Some(_) => Outcome::NotOwner,
                None => Outcome::Idle,
            }
        };
        match outcome {
            Outcome::Stop(session) => {
                match slot
                    .wait(self.bleng.begin_stop_scan(session), OPERATION_TIMEOUT_MS)
                    .await
                {
                    Ok(()) => {
                        self.log(
                            "scan.stop",
                            &format!("id={current} session={}", session.value),
                        );
                        send_frame(
                            tx,
                            &ServerFrame::StopRequested {
                                session: session.value.to_string(),
                            },
                        )
                        .await
                    }
                    Err(error) => send_host_error(tx, error).await,
                }
            }
            Outcome::NotOwner => {
                self.log("scan.stop.rejected", &format!("id={current} not-owner"));
                send_request_error(tx, "not the scan owner").await;
            }
            Outcome::Idle => {
                send_request_error(tx, "no active scan").await;
            }
        }
        Control::Continue
    }

    pub(super) async fn run_scan(
        self: Arc<Self>,
        handoff: ScanHandoff,
        session: ScanSessionId,
        millis: Option<u64>,
    ) {
        let deadline = millis.and_then(|value| {
            tokio::time::Instant::now().checked_add(Duration::from_millis(value))
        });
        let mut stopped = false;
        loop {
            let event = if let Some(deadline) = deadline {
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    break;
                }
                match tokio::time::timeout(deadline - now, handoff.delivery.next_event()).await {
                    Ok(result) => result,
                    Err(_) => break,
                }
            } else {
                handoff.delivery.next_event().await
            };
            match event {
                Ok(ScanEvent::Advertisement { advertisement }) => {
                    let overflowed = self.broadcast_event(&advertisement);
                    self.handle_overflow(overflowed).await;
                }
                Ok(ScanEvent::Started { .. }) => {}
                Ok(ScanEvent::Stopped { .. }) => {
                    stopped = true;
                    break;
                }
                Err(_) => break,
            }
        }
        if !stopped {
            self.stop_scan_best_effort(session).await;
        }
        let overflowed = self.finish_scan(session);
        self.handle_overflow(overflowed).await;
    }

    pub(super) async fn stop_scan_best_effort(self: &Arc<Self>, session: ScanSessionId) {
        if let Ok(op) = self.bleng.begin_stop_scan(session) {
            let _ = op.wait(OPERATION_TIMEOUT_MS).await;
        }
    }

    pub(super) fn broadcast_event(
        self: &Arc<Self>,
        advertisement: &AdvertisementObservation,
    ) -> Vec<(String, u64)> {
        let frame = ServerFrame::Event {
            peripheral: advertisement.peripheral_id.value.to_string(),
            rssi: advertisement.rssi,
            name: advertisement.local_name.clone(),
            services: advertisement
                .advertised_services
                .iter()
                .map(|uuid| uuid.value.clone())
                .collect(),
            manufacturer_data: advertisement
                .manufacturer_data
                .iter()
                .map(|entry| WireManufacturerData {
                    company_id: entry.company_id,
                    payload: base64_encode(&entry.payload),
                })
                .collect(),
            service_data: advertisement
                .service_data
                .iter()
                .map(|entry| WireServiceData {
                    service_uuid: entry.service_uuid.clone(),
                    payload: base64_encode(&entry.payload),
                })
                .collect(),
            connectable: advertisement.connectable,
        };
        let state = self.lock_state();
        let mut overflowed = Vec::new();
        for (id, lease) in &state.leases {
            if lease.connected && lease.hello_completed && lease.observing {
                match lease.sender.try_send(frame.clone()) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        overflowed.push((id.clone(), lease.lease_id))
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => {}
                }
            }
        }
        overflowed
    }

    pub(super) fn complete_scan_locked(
        state: &mut super::DaemonState,
        session: ScanSessionId,
    ) -> Vec<(String, u64)> {
        let is_current = state
            .scan
            .as_ref()
            .is_some_and(|active| active.session == session);
        if !is_current {
            return Vec::new();
        }
        state.scan = None;
        let frame = ServerFrame::ScanDone {
            session: session.value.to_string(),
        };
        let mut overflowed = Vec::new();
        for (id, lease) in &mut state.leases {
            lease.owner = false;
            if lease.observing {
                lease.observing = false;
                if lease.connected && lease.hello_completed {
                    match lease.sender.try_send(frame.clone()) {
                        Ok(()) => {}
                        Err(mpsc::error::TrySendError::Full(_)) => {
                            overflowed.push((id.clone(), lease.lease_id))
                        }
                        Err(mpsc::error::TrySendError::Closed(_)) => {}
                    }
                }
            }
        }
        overflowed
    }

    pub(super) fn finish_scan(self: &Arc<Self>, session: ScanSessionId) -> Vec<(String, u64)> {
        let mut state = self.lock_state();
        Self::complete_scan_locked(&mut state, session)
    }

    /// Removes overflowed leases fail-closed: their connection is signalled to
    /// end and, if a removed lease owned the scan, that scan is completed atomically
    /// and returned to stop on the native host.
    pub(super) fn evict(
        self: &Arc<Self>,
        ids: Vec<(String, u64)>,
    ) -> (Vec<ScanSessionId>, Vec<(String, u64)>) {
        let mut sessions = Vec::new();
        let mut more_overflowed = Vec::new();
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
                if let Some(lease) = state.leases.remove(&id) {
                    lease.close.signal();
                    let owned_session = state
                        .scan
                        .as_ref()
                        .filter(|active| active.owner_lease_id == lease.lease_id)
                        .map(|active| active.session);
                    if let Some(session) = owned_session {
                        more_overflowed.extend(Self::complete_scan_locked(&mut state, session));
                        sessions.push(session);
                    }
                    teardowns.push(Teardown {
                        connections: lease.connections.into_iter().collect(),
                        subscriptions: lease
                            .subscriptions
                            .into_iter()
                            .map(|(subscription, record)| {
                                (subscription, record.connection, record.session)
                            })
                            .collect(),
                        auto_connects: lease.auto_connects.into_values().collect(),
                    });
                }
            }
        }
        for teardown in teardowns {
            self.spawn_teardown(teardown);
        }
        (sessions, more_overflowed)
    }

    pub(super) async fn handle_overflow(self: &Arc<Self>, overflowed: Vec<(String, u64)>) {
        let mut pending = overflowed;
        while !pending.is_empty() {
            let (sessions, more) = self.evict(std::mem::take(&mut pending));
            pending.extend(more);
            for session in sessions {
                self.stop_scan_best_effort(session).await;
            }
        }
    }
}
