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
                None,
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
            Won {
                stop_requested: Arc<std::sync::atomic::AtomicBool>,
                stop_trigger: Arc<tokio::sync::Notify>,
                done_tx: tokio::sync::watch::Sender<bool>,
            },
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
                            let (active, stop_requested, stop_trigger, done_tx) =
                                ActiveScan::new(session, current.to_owned(), lease_id, owner_label);
                            state.scan = Some(active);
                            StartOutcome::Won {
                                stop_requested,
                                stop_trigger,
                                done_tx,
                            }
                        }
                        Err(mpsc::error::TrySendError::Full(_)) => StartOutcome::WonOverflowed,
                        Err(mpsc::error::TrySendError::Closed(_)) => StartOutcome::WonClosed,
                    }
                } else {
                    StartOutcome::LeaseGone
                }
            };

        match outcome {
            StartOutcome::LeaseGone => {
                let daemon = Arc::clone(self);
                self.spawn_tracked(async move {
                    daemon.stop_scan_best_effort(session).await;
                });
                return Control::Close;
            }
            StartOutcome::WonClosed => {
                // The client's writer closed while `begin_scan_lane` waited; stop the physical
                // scan in a tracked task and treat as abrupt transport drop (preserving grace).
                let daemon = Arc::clone(self);
                self.spawn_tracked(async move {
                    daemon.stop_scan_best_effort(session).await;
                });
                return Control::Abrupt;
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
            StartOutcome::Won {
                stop_requested,
                stop_trigger,
                done_tx,
            } => {
                self.log(
                    "scan.start",
                    &format!(
                        "id={current} session={} window_ms={millis:?} filters={filter_count}",
                        session.value
                    ),
                );
                let daemon = Arc::clone(self);
                self.spawn_tracked(async move {
                    daemon
                        .run_scan(
                            handoff,
                            session,
                            millis,
                            stop_requested,
                            stop_trigger,
                            done_tx,
                        )
                        .await;
                });
            }
        }
        Control::Continue
    }

    pub(super) async fn scan_watch(
        self: &Arc<Self>,
        current: &str,
        lease_id: u64,
        session_token: u64,
        tx: &mpsc::Sender<ServerFrame>,
    ) -> Control {
        // Reserve a channel permit before acquiring the state lock so `Watching` is enqueued
        // atomically with `lease.observing = true`; no `Event` or `ScanDone` can overtake it.
        let Ok(permit) = tx.reserve().await else {
            return Control::Abrupt;
        };
        let mut state = self.lock_state();
        let active_session = state
            .scan
            .as_ref()
            .map(|active| active.session.value.to_string());
        let Some(lease) = state
            .leases
            .get_mut(current)
            .filter(|lease| lease.lease_id == lease_id && lease.session_token == session_token)
        else {
            return Control::Close;
        };
        match active_session {
            Some(session) => {
                lease.observing = true;
                permit.send(ServerFrame::Watching { session });
            }
            None => {
                permit.send(ServerFrame::request_error("no active scan"));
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
        stop_requested: Arc<std::sync::atomic::AtomicBool>,
        stop_trigger: Arc<tokio::sync::Notify>,
        done_tx: tokio::sync::watch::Sender<bool>,
    ) {
        let deadline = millis.and_then(|value| {
            tokio::time::Instant::now().checked_add(Duration::from_millis(value))
        });
        let mut stopped = false;
        loop {
            if self.is_shutting_down() || stop_requested.load(std::sync::atomic::Ordering::Acquire)
            {
                break;
            }
            let trigger = stop_trigger.notified();
            tokio::pin!(trigger);
            trigger.as_mut().enable();
            if stop_requested.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            let event = if let Some(deadline) = deadline {
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    break;
                }
                tokio::select! {
                    biased;
                    () = self.wait_shutdown() => break,
                    () = &mut trigger => break,
                    res = tokio::time::timeout(deadline - now, handoff.delivery.next_event()) => {
                        match res {
                            Ok(result) => result,
                            Err(_) => break,
                        }
                    }
                }
            } else {
                tokio::select! {
                    biased;
                    () = self.wait_shutdown() => break,
                    () = &mut trigger => break,
                    result = handoff.delivery.next_event() => result,
                }
            };
            match event {
                Ok(ScanEvent::Advertisement { advertisement }) => {
                    let overflowed = self.broadcast_event(&advertisement);
                    if self
                        .handle_overflow_for_scan(overflowed, Some(session))
                        .await
                    {
                        break;
                    }
                }
                Ok(ScanEvent::Started { .. }) => {}
                Ok(ScanEvent::Stopped { .. }) => {
                    stopped = true;
                    break;
                }
                Err(_) => break,
            }
        }
        if !stopped && !self.is_shutting_down() {
            // Ensure the physical scan has actually ended before publishing `ScanDone` and
            // clearing `state.scan`. If a concurrent `ScanStop` holds the stop slot (`ScanBusy`),
            // wait on `wait_native_ended()` (which works even after `ScanDelivery` overflow) and
            // retry `begin_stop_scan` if the concurrent stop failed without ending the scan.
            let drain_deadline =
                tokio::time::Instant::now() + Duration::from_millis(OPERATION_TIMEOUT_MS);
            while !handoff.delivery.is_native_ended() && !self.is_shutting_down() {
                let now = tokio::time::Instant::now();
                if now >= drain_deadline {
                    break;
                }
                let remaining = drain_deadline - now;
                let remaining_ms = u64::try_from(remaining.as_millis())
                    .unwrap_or(u64::MAX)
                    .max(1);
                let stop_result = match self.bleng.begin_stop_scan(session) {
                    Ok(op) => {
                        tokio::select! {
                            biased;
                            () = self.wait_shutdown() => break,
                            () = handoff.delivery.wait_native_ended() => break,
                            res = op.wait(remaining_ms) => res,
                        }
                    }
                    Err(err) => Err(err),
                };
                match stop_result {
                    Ok(()) => {
                        if !handoff.delivery.is_native_ended() {
                            let wait = remaining.min(Duration::from_millis(50));
                            tokio::select! {
                                biased;
                                () = self.wait_shutdown() => break,
                                () = handoff.delivery.wait_native_ended() => break,
                                () = tokio::time::sleep(wait) => break,
                            }
                        }
                    }
                    Err(BlengError::Busy { .. }) => {
                        let retry_wait = remaining.min(Duration::from_millis(50));
                        tokio::select! {
                            biased;
                            () = self.wait_shutdown() => break,
                            () = handoff.delivery.wait_native_ended() => break,
                            () = tokio::time::sleep(retry_wait) => {}
                        }
                    }
                    Err(
                        BlengError::Closed | BlengError::WorkerStopped | BlengError::TransportFault,
                    ) => {
                        break;
                    }
                    Err(_) => {
                        let retry_wait = remaining.min(Duration::from_millis(50));
                        tokio::select! {
                            biased;
                            () = self.wait_shutdown() => break,
                            () = handoff.delivery.wait_native_ended() => break,
                            () = tokio::time::sleep(retry_wait) => break,
                        }
                    }
                }
            }
        }
        let overflowed = self.finish_scan(session);
        let _ = done_tx.send(true);
        if !self.is_shutting_down() {
            self.handle_overflow(overflowed).await;
        }
    }

    /// Signals `run_scan` (sole owner of `finish_scan`) to stop `session` and awaits until
    /// `state.scan` has been cleared and `ScanDone` has been enqueued (or daemon shutdown begins).
    pub(super) async fn stop_scan_and_wait(self: &Arc<Self>, session: ScanSessionId) {
        if self.is_shutting_down() {
            return;
        }
        let handle = {
            let state = self.lock_state();
            state
                .scan
                .as_ref()
                .filter(|active| active.session == session)
                .map(|active| {
                    (
                        Arc::clone(&active.stop_requested),
                        Arc::clone(&active.stop_trigger),
                        active.done.clone(),
                    )
                })
        };
        let Some((stop_requested, stop_trigger, mut done_rx)) = handle else {
            return;
        };
        stop_requested.store(true, std::sync::atomic::Ordering::Release);
        stop_trigger.notify_one();
        tokio::select! {
            biased;
            () = self.wait_shutdown() => {}
            _ = done_rx.wait_for(|done| *done) => {}
        }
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
            if lease.connected() && lease.hello_completed && lease.observing {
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
                if lease.connected() && lease.hello_completed {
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
    /// end and, if a removed lease owned the scan, that session is returned so the
    /// caller stops it on the native host before `ScanDone` is published.
    pub(super) fn evict(
        self: &Arc<Self>,
        ids: Vec<(String, u64)>,
    ) -> (Vec<ScanSessionId>, Vec<(String, u64)>) {
        let mut sessions = Vec::new();
        let more_overflowed = Vec::new();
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
                        sessions.push(session);
                    }
                    teardowns.push(Teardown::from(lease));
                }
            }
        }
        for teardown in teardowns {
            self.spawn_teardown(teardown);
        }
        (sessions, more_overflowed)
    }

    pub(super) async fn handle_overflow(self: &Arc<Self>, overflowed: Vec<(String, u64)>) {
        let _ = self.handle_overflow_for_scan(overflowed, None).await;
    }

    /// Processes overflowed leases. When called from `run_scan` for `current_scan`, returns `true`
    /// if the scan's own owner was evicted instead of awaiting `stop_scan_and_wait(current_scan)`
    /// (which would wait on `run_scan` itself).
    async fn handle_overflow_for_scan(
        self: &Arc<Self>,
        overflowed: Vec<(String, u64)>,
        current_scan: Option<ScanSessionId>,
    ) -> bool {
        let mut pending = overflowed;
        let mut stop_current = false;
        while !pending.is_empty() && !self.is_shutting_down() {
            let (sessions, more) = self.evict(std::mem::take(&mut pending));
            pending.extend(more);
            for session in sessions {
                if current_scan == Some(session) {
                    stop_current = true;
                } else {
                    self.stop_scan_and_wait(session).await;
                }
            }
        }
        stop_current
    }
}
