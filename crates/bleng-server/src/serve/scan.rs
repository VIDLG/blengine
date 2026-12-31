//! Scanning: start, watch, stop, broadcast, and the failure paths around them.
//!
//! One scan is owned by one lease and observed by the others; the backend sees a single
//! scan. Overflow and grace expiry stop the owner's scan instead of letting two run.

use super::*;
use bleng_core::{FailureDomain, ScanStopResult};

pub(super) struct ScanClient<'a> {
    pub(super) slot: &'a OperationSlot,
    pub(super) current: &'a str,
    pub(super) lease_id: u64,
    pub(super) session_token: u64,
    pub(super) tx: &'a mpsc::Sender<ServerFrame>,
}

impl Daemon {
    pub(super) async fn scan_start(
        self: &Arc<Self>,
        client: ScanClient<'_>,
        millis: Option<u64>,
        options: ScanOptions,
    ) -> Control {
        let daemon = self;
        let ScanClient {
            slot,
            current,
            lease_id,
            session_token,
            tx,
        } = client;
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
            let state = daemon.lock_state();
            state.scan.as_ref().map(|active| active.owner_label.clone())
        };
        if let Some(owner) = busy {
            daemon.log("scan.busy", &format!("id={current} owner={owner}"));
            send_frame(tx, &ServerFrame::Busy { owner }).await;
            return Control::Continue;
        }

        let filter_count = filter_predicate_count(&options);
        let handoff = match daemon.bleng.begin_scan_lane(options) {
            Ok(handoff) => handoff,
            Err(error) => {
                send_host_error(tx, error).await;
                return Control::Continue;
            }
        };
        let started = daemon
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
            Won(super::ActiveScanControls),
            WonOverflowed,
            WonClosed,
            Lost(String),
            LeaseGone,
        }
        let outcome =
            {
                let mut state = daemon.lock_state();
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
                            let (active, controls) =
                                ActiveScan::new(session, current.to_owned(), lease_id, owner_label);
                            state.scan = Some(active);
                            StartOutcome::Won(controls)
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
                let daemon = Arc::clone(daemon);
                daemon.spawn_tracked({
                    let daemon = Arc::clone(&daemon);
                    async move {
                        daemon.stop_scan_best_effort(session).await;
                    }
                });
                return Control::Close;
            }
            StartOutcome::WonClosed => {
                // The client's writer closed while `begin_scan_lane` waited; stop the physical
                // scan in a tracked task and treat as abrupt transport drop (preserving grace).
                let bg = Arc::clone(daemon);
                daemon.spawn_tracked(async move {
                    bg.stop_scan_best_effort(session).await;
                });
                return Control::Abrupt;
            }
            StartOutcome::WonOverflowed => {
                let bg = Arc::clone(daemon);
                let owner = current.to_owned();
                daemon.spawn_tracked(async move {
                    bg.stop_scan_best_effort(session).await;
                    bg.handle_overflow(vec![(owner, lease_id)]).await;
                });
                return Control::Close;
            }
            StartOutcome::Lost(owner) => {
                // Another client won the race; stop the scan we just started before awaiting
                // `Busy` delivery so dropping `dispatch` cannot orphan the physical scan.
                let bg = Arc::clone(daemon);
                daemon.spawn_tracked(async move {
                    bg.stop_scan_best_effort(session).await;
                });
                send_frame(tx, &ServerFrame::Busy { owner }).await;
            }
            StartOutcome::Won(controls) => {
                daemon.log(
                    "scan.start",
                    &format!(
                        "id={current} session={} window_ms={millis:?} filters={filter_count}",
                        session.value
                    ),
                );
                let bg = Arc::clone(daemon);
                daemon.spawn_tracked(async move {
                    bg.run_scan(handoff, session, millis, controls).await;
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
            Stop {
                session: ScanSessionId,
                stopping: Arc<std::sync::atomic::AtomicBool>,
            },
            NotOwner,
            Idle,
        }
        let outcome = {
            let state = self.lock_state();
            match &state.scan {
                Some(active) if active.owner == current && active.owner_lease_id == lease_id => {
                    Outcome::Stop {
                        session: active.session,
                        stopping: Arc::clone(&active.stopping),
                    }
                }
                Some(_) => Outcome::NotOwner,
                None => Outcome::Idle,
            }
        };
        match outcome {
            Outcome::Stop { session, stopping } => {
                if stopping.load(std::sync::atomic::Ordering::Acquire) {
                    self.log(
                        "scan.stop",
                        &format!("id={current} session={} (already-stopping)", session.value),
                    );
                    send_frame(
                        tx,
                        &ServerFrame::StopRequested {
                            session: session.value.to_string(),
                        },
                    )
                    .await;
                    return Control::Continue;
                }
                match slot
                    .wait(
                        self,
                        self.bleng.begin_stop_scan(session),
                        OPERATION_TIMEOUT_MS,
                    )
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
                    Err(BlengError::Busy { .. })
                        if stopping.load(std::sync::atomic::Ordering::Acquire) =>
                    {
                        self.log(
                            "scan.stop",
                            &format!("id={current} session={} (raced-auto-stop)", session.value),
                        );
                        send_frame(
                            tx,
                            &ServerFrame::StopRequested {
                                session: session.value.to_string(),
                            },
                        )
                        .await
                    }
                    Err(BlengError::NotReady {
                        reason: bleng::BlengNotReadyReason::ScanNotActive,
                    }) => {
                        send_request_error(tx, "no active scan").await;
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
        controls: super::ActiveScanControls,
    ) {
        let super::ActiveScanControls {
            stop_requested,
            stopping,
            stop_trigger,
            done_tx,
        } = controls;
        let deadline = millis.and_then(|value| {
            tokio::time::Instant::now().checked_add(Duration::from_millis(value))
        });
        let mut terminal = None;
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
                end => {
                    terminal = Some(end);
                    break;
                }
            }
        }
        let mut stop_error = None;
        if !handoff.delivery.is_native_ended() && !self.is_shutting_down() {
            stopping.store(true, std::sync::atomic::Ordering::Release);
            // Seek native confirmation before publishing `ScanDone`. If a concurrent
            // `ScanStop` holds the stop slot (`ScanBusy`),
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
                        // Await `op.wait()` rather than breaking early on `wait_native_ended()` so
                        // `StopReservation` retires on `CommandCompleted` before `ScanDone` lets
                        // callers start the next scan.
                        tokio::select! {
                            biased;
                            () = self.wait_shutdown() => break,
                            res = op.wait(remaining_ms) => res,
                        }
                    }
                    Err(err) => Err(err),
                };
                stop_error = stop_result.err();
                match &stop_error {
                    None => {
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
                    Some(
                        BlengError::Closed | BlengError::WorkerStopped | BlengError::TransportFault,
                    ) => break,
                    Some(error) => {
                        let retry = matches!(
                            error,
                            BlengError::Busy { .. } | BlengError::ResourceExhausted { .. }
                        );
                        let retry_wait = remaining.min(Duration::from_millis(50));
                        tokio::select! {
                            biased;
                            () = self.wait_shutdown() => break,
                            () = handoff.delivery.wait_native_ended() => break,
                            () = tokio::time::sleep(retry_wait) => {}
                        }
                        if !retry {
                            break;
                        }
                    }
                }
            }
        }
        // A deadline or teardown trigger can win the select before the terminal is pulled.
        // The ended lane retains it behind at most one bounded backlog of advertisements.
        while terminal.is_none() && handoff.delivery.is_ended() {
            match handoff.delivery.next_event().await {
                Ok(ScanEvent::Advertisement { .. }) => continue,
                end => terminal = Some(end),
            }
        }
        let failure = match terminal {
            Some(Ok(ScanEvent::Stopped { scan_id, result })) if scan_id == session => {
                match result {
                    ScanStopResult::Ok { .. } => None,
                    ScanStopResult::Err { error } => Some(bleng::failure::ble_failure(
                        FailureDomain::Operation,
                        "ble",
                        error,
                    )),
                }
            }
            Some(Err(error)) => Some(error.into()),
            _ => {
                let unconfirmed = if self.is_shutting_down() {
                    BlengError::Closed
                } else {
                    BlengError::Timeout
                };
                Some(stop_error.unwrap_or(unconfirmed).into())
            }
        };
        let overflowed = self.finish_scan(session, failure);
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
            if lease.observing && matches!(lease.try_send(frame.clone()), LeaseSend::Overflowed) {
                overflowed.push((id.clone(), lease.lease_id));
            }
        }
        overflowed
    }

    pub(super) fn complete_scan_locked(
        state: &mut super::DaemonState,
        session: ScanSessionId,
        failure: Option<OperationFailure>,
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
            failure,
        };
        let mut overflowed = Vec::new();
        for (id, lease) in &mut state.leases {
            lease.owner = false;
            if lease.observing {
                lease.observing = false;
                if matches!(lease.try_send(frame.clone()), LeaseSend::Overflowed) {
                    overflowed.push((id.clone(), lease.lease_id));
                }
            }
        }
        overflowed
    }

    pub(super) fn finish_scan(
        self: &Arc<Self>,
        session: ScanSessionId,
        failure: Option<OperationFailure>,
    ) -> Vec<(String, u64)> {
        let mut state = self.lock_state();
        Self::complete_scan_locked(&mut state, session, failure)
    }
}
