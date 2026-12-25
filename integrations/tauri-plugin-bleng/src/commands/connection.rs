use super::*;

/// Submits a connect. The link is not up yet: [`wait_connect`] is the answer, and
/// [`cancel_operation`] may interrupt it in between.
pub(crate) async fn begin_connect_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    peripheral: String,
) -> CommandResult<OperationView> {
    submit_connect(state, owner_webview, peripheral, false).await
}

#[cfg(test)]
pub async fn begin_connect(
    state: State<'_, Arc<HostState>>,
    peripheral: String,
) -> CommandResult<OperationView> {
    begin_connect_for_webview(&state, None, peripheral).await
}

/// Submits a standing "connect whenever the peer appears" link.
///
/// A separate verb rather than an option: the contract differs, and a platform without a native
/// equivalent refuses instead of silently connecting once.
pub(crate) async fn begin_auto_connect_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    peripheral: String,
) -> CommandResult<OperationView> {
    submit_connect(state, owner_webview, peripheral, true).await
}

#[cfg(test)]
pub async fn begin_auto_connect(
    state: State<'_, Arc<HostState>>,
    peripheral: String,
) -> CommandResult<OperationView> {
    begin_auto_connect_for_webview(&state, None, peripheral).await
}

async fn submit_connect(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    peripheral: String,
    auto_connect: bool,
) -> CommandResult<OperationView> {
    state.ask_permission();
    let peripheral = id_arg(&peripheral, "peripheral")?;
    let bleng = state.owner()?;
    let reservation = state.reserve_submission_for_webview(&bleng, owner_webview)?;
    let handoff = bleng
        .begin_connect_lane(PeripheralId { value: peripheral }, auto_connect)
        .map_err(Failure::host)?;
    let operation = reservation.commit(Submitted::Connect {
        command: handoff.operation,
        lane: handoff.lane,
    })?;
    Ok(OperationView { operation })
}

/// Waits for a submitted connect's typed terminal.
///
/// Resolving is the only way a window learns the link is up; the connection id in the receipt is
/// what the link commands need. A link that dies later is pulled with [`connection_end`], which is
/// retained, so a window that learns about the link late still learns about its end.
pub(crate) async fn wait_connect_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<ConnectionView> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let budget = timeout_of(timeout_ms)?;
    let (wait_guard, (command, lane)) = state.begin_wait_matching_for_webview(
        operation,
        owner_webview,
        "wait_connect",
        Submitted::into_connect,
    )?;
    wait_guard
        .wait_and_install(command, budget, move |state, connection| {
            state.install_link(connection, lane);
            connection.into_view()
        })
        .await
}

#[cfg(test)]
pub async fn wait_connect(
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<ConnectionView> {
    wait_connect_for_webview(&state, None, operation, timeout_ms).await
}

/// The retained end of one link.
///
/// Resolves immediately when the end was already observed (including before this window started
/// listening), and otherwise waits for it up to `timeoutMs`. Repeated calls return the same end,
/// like the React Native adapter's `connection.awaitEnd`.
#[tauri::command]
pub async fn connection_end(
    state: State<'_, Arc<HostState>>,
    connection: String,
    timeout_ms: Option<u64>,
) -> CommandResult<ConnectionEndedView> {
    let connection = id_arg(&connection, "connection")?;
    let budget = timeout_of(timeout_ms)?;
    let generation = state.owner_generation();
    let deadline = Instant::now() + Duration::from_millis(budget);
    loop {
        // Register the waiter before reading, so an end recorded right now is not missed:
        // `notify_waiters` only wakes waiters that are already registered, and an unpolled
        // `Notified` is not one of them.
        let notice = state.links.notice();
        tokio::pin!(notice);
        notice.as_mut().enable();
        if let Some(end) = state.links.retained(connection) {
            state.mark_connection_subscriptions_disconnected(connection);
            return Ok(end);
        }
        if state.is_retired() || state.owner_generation() != generation {
            return Err(Failure::shutting_down());
        }
        if !state.links.knows(connection) {
            return Err(Failure::unknown_connection(connection));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Failure::lane_timeout("connection", budget));
        }
        if tokio::time::timeout(remaining, notice.as_mut())
            .await
            .is_err()
        {
            return Err(Failure::lane_timeout("connection", budget));
        }
    }
}

/// Submits a disconnect. The link's end is the connection lane's fact; this receipt only says the
/// platform accepted the teardown request.
pub(crate) async fn begin_disconnect_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    submit_for_webview(state, owner_webview, |bleng| {
        bleng.begin_disconnect(ConnectionId { value: connection })
    })
    .await
}

#[cfg(test)]
pub async fn begin_disconnect(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    begin_disconnect_for_webview(&state, None, connection).await
}
