//! Scanning: start, watch, stop, broadcast, and the failure paths around them.
//!
//! One scan is owned by one lease and observed by the others; the backend sees a single
//! scan. Overflow and grace expiry stop the owner's scan instead of letting two run.

use super::*;

impl Daemon {
    pub(super) async fn scan_start(
        self: &Arc<Self>,
        current: &str,
        tx: &mpsc::Sender<ServerFrame>,
        millis: Option<u64>,
        options: ScanOptions,
    ) -> Control {
        let busy = {
            let state = self.state.lock().unwrap();
            state.scan.as_ref().map(|active| active.owner.clone())
        };
        if let Some(owner) = busy {
            self.log("scan.busy", &format!("id={current} owner={owner}"));
            send_frame(tx, &ServerFrame::Busy { owner }).await;
            return Control::Continue;
        }

        let filter_count = filter_predicate_count(&options);
        let scan = self.host.lock().await.begin_scan(options);
        let scan = match scan {
            Ok(scan) => scan,
            Err(error) => {
                send_host_error(tx, &error).await;
                return Control::Continue;
            }
        };
        let recorded = self
            .slot
            .record(OperationKindDto::ScanStart, scan.operation());
        let started = scan.wait_started(OPERATION_TIMEOUT_MS).await;
        drop(recorded);
        let session = match started {
            Ok(session) => session,
            Err(error) => {
                send_host_error(tx, &error).await;
                return Control::Continue;
            }
        };

        enum StartOutcome {
            Won,
            Lost(String),
        }
        let outcome = {
            let mut state = self.state.lock().unwrap();
            if let Some(active) = &state.scan {
                StartOutcome::Lost(active.owner.clone())
            } else {
                state.scan = Some(ActiveScan {
                    session,
                    owner: current.to_owned(),
                });
                if let Some(lease) = state.leases.get_mut(current) {
                    lease.observing = true;
                    lease.owner = true;
                }
                StartOutcome::Won
            }
        };

        match outcome {
            StartOutcome::Lost(owner) => {
                // Another client won the race; stop the scan we just started.
                send_frame(tx, &ServerFrame::Busy { owner }).await;
                self.stop_scan_best_effort(session).await;
                let overflowed = self.finish_scan(session);
                self.evict(overflowed);
            }
            StartOutcome::Won => {
                self.log(
                    "scan.start",
                    &format!(
                        "id={current} session={} window_ms={millis:?} filters={filter_count}",
                        session.value
                    ),
                );
                send_frame(
                    tx,
                    &ServerFrame::ScanStarted {
                        session: session.value.to_string(),
                    },
                )
                .await;
                let daemon = Arc::clone(self);
                tokio::spawn(async move {
                    daemon.run_scan(scan, session, millis).await;
                });
            }
        }
        Control::Continue
    }

    pub(super) async fn scan_watch(
        self: &Arc<Self>,
        current: &str,
        tx: &mpsc::Sender<ServerFrame>,
    ) -> Control {
        let session = {
            let mut state = self.state.lock().unwrap();
            match &state.scan {
                Some(active) => {
                    let session = active.session;
                    if let Some(lease) = state.leases.get_mut(current) {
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
                send_frame(
                    tx,
                    &ServerFrame::Error {
                        category: ErrorCategoryDto::Scan,
                        code: None,
                        message: "no active scan".to_owned(),
                    },
                )
                .await
            }
        }
        Control::Continue
    }

    pub(super) async fn scan_stop(
        self: &Arc<Self>,
        current: &str,
        tx: &mpsc::Sender<ServerFrame>,
    ) -> Control {
        enum Outcome {
            Stop(ScanSessionId),
            NotOwner,
            Idle,
        }
        let outcome = {
            let state = self.state.lock().unwrap();
            match &state.scan {
                Some(active) if active.owner == current => Outcome::Stop(active.session),
                Some(_) => Outcome::NotOwner,
                None => Outcome::Idle,
            }
        };
        match outcome {
            Outcome::Stop(session) => {
                let host = self.host.lock().await;
                match host.stop_scan(session, OPERATION_TIMEOUT_MS).await {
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
                    Err(error) => send_host_error(tx, &error).await,
                }
            }
            Outcome::NotOwner => {
                self.log("scan.stop.rejected", &format!("id={current} not-owner"));
                send_frame(
                    tx,
                    &ServerFrame::Error {
                        category: ErrorCategoryDto::Scan,
                        code: None,
                        message: "not the scan owner".to_owned(),
                    },
                )
                .await
            }
            Outcome::Idle => {
                send_frame(
                    tx,
                    &ServerFrame::Error {
                        category: ErrorCategoryDto::Scan,
                        code: None,
                        message: "no active scan".to_owned(),
                    },
                )
                .await
            }
        }
        Control::Continue
    }

    pub(super) async fn run_scan(
        self: Arc<Self>,
        scan: ScanHandle,
        session: ScanSessionId,
        millis: Option<u64>,
    ) {
        let deadline =
            millis.map(|value| tokio::time::Instant::now() + Duration::from_millis(value));
        let mut stopped = false;
        loop {
            let event = if let Some(deadline) = deadline {
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    break;
                }
                match tokio::time::timeout(deadline - now, scan.next_event()).await {
                    Ok(result) => result,
                    Err(_) => break,
                }
            } else {
                scan.next_event().await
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
        self.evict(overflowed);
    }

    pub(super) async fn stop_scan_best_effort(self: &Arc<Self>, session: ScanSessionId) {
        let host = self.host.lock().await;
        let _ = host.stop_scan(session, OPERATION_TIMEOUT_MS).await;
    }

    pub(super) fn broadcast_event(
        self: &Arc<Self>,
        advertisement: &AdvertisementObservation,
    ) -> Vec<String> {
        let frame = ServerFrame::Event {
            peripheral: advertisement.peripheral_id.value.to_string(),
            rssi: advertisement.rssi,
            name: advertisement.local_name.clone(),
            services: advertisement
                .advertised_services
                .iter()
                .map(|uuid| uuid.value.clone())
                .collect(),
        };
        let state = self.state.lock().unwrap();
        let mut overflowed = Vec::new();
        for (id, lease) in &state.leases {
            if lease.observing {
                match lease.sender.try_send(frame.clone()) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => overflowed.push(id.clone()),
                    Err(mpsc::error::TrySendError::Closed(_)) => {}
                }
            }
        }
        overflowed
    }

    pub(super) fn finish_scan(self: &Arc<Self>, session: ScanSessionId) -> Vec<String> {
        let mut state = self.state.lock().unwrap();
        if state
            .scan
            .as_ref()
            .map(|active| active.session == session)
            .unwrap_or(false)
        {
            state.scan = None;
        }
        for lease in state.leases.values_mut() {
            lease.owner = false;
        }
        let frame = ServerFrame::ScanDone {
            session: session.value.to_string(),
        };
        let mut overflowed = Vec::new();
        for (id, lease) in &state.leases {
            if lease.observing {
                match lease.sender.try_send(frame.clone()) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => overflowed.push(id.clone()),
                    Err(mpsc::error::TrySendError::Closed(_)) => {}
                }
            }
        }
        overflowed
    }

    /// Removes overflowed leases fail-closed: their connection is signalled to
    /// end and, if a removed lease owned the scan, that scan is returned to stop.
    pub(super) fn evict(self: &Arc<Self>, ids: Vec<String>) -> Vec<ScanSessionId> {
        let mut sessions = Vec::new();
        let mut teardowns = Vec::new();
        {
            let mut state = self.state.lock().unwrap();
            for id in ids {
                if let Some(lease) = state.leases.remove(&id) {
                    lease.close.notify_one();
                    let owned = state
                        .scan
                        .as_ref()
                        .map(|active| active.owner == id)
                        .unwrap_or(false);
                    if owned && let Some(active) = state.scan.take() {
                        sessions.push(active.session);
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
                    });
                }
            }
        }
        for teardown in teardowns {
            self.spawn_teardown(teardown);
        }
        sessions
    }

    pub(super) async fn handle_overflow(self: &Arc<Self>, overflowed: Vec<String>) {
        if overflowed.is_empty() {
            return;
        }
        let sessions = self.evict(overflowed);
        for session in sessions {
            self.stop_scan_best_effort(session).await;
            let more = self.finish_scan(session);
            self.evict(more);
        }
    }
}
