use super::*;

fn optional_scan_session(session: Option<String>) -> CommandResult<Option<ScanSessionId>> {
    session
        .map(|value| id_arg(&value, "session").map(|value| ScanSessionId { value }))
        .transpose()
}

/// Submits one scan. The confirmed session is [`wait_scan_started`]; advertisements and the lane's
/// end are pulled with [`scan_next`].
#[tauri::command]
pub async fn begin_scan(
    state: State<'_, Arc<HostState>>,
    millis: Option<u64>,
    filters: Option<ScanFilters>,
) -> CommandResult<OperationView> {
    state.ask_permission();
    if let Some(ms) = millis
        && !(1..=MAX_OPERATION_TIMEOUT_MS).contains(&ms)
    {
        return Err(Failure::input(
            "invalid_timeout",
            "scan duration must be an integer between 1 ms and 24 hours",
        ));
    }
    let options: ScanOptions = filters
        .unwrap_or_default()
        .scan_options()
        .map_err(|detail| Failure::input("invalid_filter", detail.to_string()))?;
    let bleng = state.owner()?;
    if let Some(lane) = state.scan_lane() {
        if lane.is_natively_ended() {
            // The previous scan already settled via stop, auto-stop, or native end (even if
            // locally detached); retire its lane slot so a subsequent scan can start cleanly.
            state.take_scan_if(lane.session);
        } else {
            return Err(Failure::scan_active());
        }
    }
    if state.pending_scan_session().is_some() {
        return Err(Failure::scan_active());
    }
    let reservation = state.reserve_submission(&bleng)?;
    state.prune_ended_scan_starts();
    let handoff = bleng.begin_scan_lane(options).map_err(Failure::host)?;
    let timer = millis.map(|duration| {
        crate::host::ScanTimer::start(
            &state,
            &bleng,
            Arc::clone(&handoff.operation),
            Arc::clone(&handoff.delivery),
            duration,
        )
    });
    let operation = reservation.commit(Submitted::ScanStart {
        command: handoff.operation,
        delivery: handoff.delivery,
        timer,
    })?;
    Ok(OperationView { operation })
}

/// Consumes a scan start: the confirmed session, plus the lane registered from that instant, so an
/// advertisement the peer sent while this wait was pending is already readable.
#[tauri::command]
pub async fn wait_scan_started(
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<ScanStartedView> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let wait_guard = state.begin_wait(operation)?;
    let ScanStartSubmission {
        command,
        delivery,
        timer,
    } = wait_guard
        .clone_submitted()
        .into_scan_start()
        .map_err(|kind| Failure::wrong_operation(operation, kind, "wait_scan_started"))?;
    let budget = timeout_of(timeout_ms)?;
    let kind = command.kind();
    let receipt = timer.clone();
    let wait = async move {
        match receipt {
            Some(timer) => timer.wait_started(budget).await,
            None => command.wait(budget).await,
        }
    };
    wait_guard
        .wait_and_install_with(kind, wait, move |state, session| {
            state.install_scan(session, delivery, timer);
            session.into_view()
        })
        .await
}

/// The next scan lane item: an advertisement, the stop receipt, or the lane's own failure.
#[tauri::command]
pub async fn scan_next(
    state: State<'_, Arc<HostState>>,
    session: Option<String>,
    timeout_ms: Option<u64>,
) -> CommandResult<ScanEventView> {
    // A successful batch contains at least one item and never exceeds its limit.
    let mut items = scan_next_batch(state, session, Some(1), timeout_ms).await?;
    Ok(items.pop().expect("nonempty scan batch"))
}

/// Drains up to `max_items` scan lane items in one IPC crossing (waiting for at least one).
#[tauri::command]
pub async fn scan_next_batch(
    state: State<'_, Arc<HostState>>,
    session: Option<String>,
    max_items: Option<u32>,
    timeout_ms: Option<u64>,
) -> CommandResult<Vec<ScanEventView>> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let expected = optional_scan_session(session)?;
    let limit = batch_limit_of(max_items, "maxItems")?;
    let lane = state.scan_lane().ok_or_else(Failure::no_scan)?;
    if expected.is_some_and(|session| lane.session != session) {
        return Err(Failure::no_scan());
    }
    let budget = timeout_of(timeout_ms)?;
    let deadline = Instant::now() + Duration::from_millis(budget);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining, lane.delivery.next_events(limit)).await {
            Err(_) => return Err(Failure::lane_timeout("scan", budget)),
            Ok(Ok(events)) => {
                let mut views = Vec::with_capacity(events.len());
                let mut ended = false;
                for event in events {
                    if let Ok(view) = ScanEventView::try_from(event) {
                        if matches!(view, ScanEventView::Ended { .. }) {
                            ended = true;
                        }
                        views.push(view);
                    }
                }
                if ended {
                    state.take_scan_if(lane.session);
                }
                if views.is_empty() {
                    continue;
                }
                return Ok(views);
            }
            Ok(Err(error)) => {
                if !matches!(
                    error,
                    bleng::lanes::ScanDeliveryError::PullBusy
                        | bleng::lanes::ScanDeliveryError::Detached
                ) {
                    state.detach_scan_if(Some(lane.session));
                }
                return Err(Failure::host(error));
            }
        }
    }
}

/// Submits a stop for the window's live scan.
#[tauri::command]
pub async fn begin_scan_stop(
    state: State<'_, Arc<HostState>>,
    session: Option<String>,
) -> CommandResult<OperationView> {
    let bleng = state.owner()?;
    let expected = optional_scan_session(session)?;
    // A stop targets native work, not the unread events of a completed scan.
    let active = state
        .scan_lane()
        .filter(|lane| !lane.is_natively_ended())
        .map(|lane| lane.session)
        .or_else(|| state.pending_scan_session())
        .ok_or_else(Failure::no_scan)?;
    if expected.is_some_and(|session| active != session) {
        return Err(Failure::no_scan());
    }
    let reservation = state.reserve_submission(&bleng)?;
    let command = bleng.begin_stop_scan(active).map_err(Failure::host)?;
    let operation = reservation.commit(Submitted::StopScan {
        command,
        session: active,
    })?;
    Ok(OperationView { operation })
}

/// Detaches the window's local scan observation lane without stopping native scanning.
#[tauri::command]
pub async fn detach_scan(
    state: State<'_, Arc<HostState>>,
    session: Option<String>,
) -> CommandResult<()> {
    let expected = optional_scan_session(session)?;
    state.detach_scan_if(expected);
    Ok(())
}
