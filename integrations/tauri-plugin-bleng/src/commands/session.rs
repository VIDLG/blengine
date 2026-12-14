use super::*;

/// The live owner described the way this window sees it.
fn start_view(state: &HostState, bleng: &Bleng) -> StartView {
    let capabilities = state.capabilities();
    let (adapter, adapter_version) = state
        .adapter
        .snapshot()
        .unwrap_or_else(|| (bleng.adapter_snapshot(), 0));
    StartView {
        platform: capabilities.platform,
        contract_version: capabilities.contract_version,
        adapter,
        adapter_version,
        scan: match state
            .scan_lane()
            .filter(|lane| !(lane.is_detached() && lane.is_natively_ended()))
            .map(|lane| lane.session)
            .or_else(|| state.pending_scan_session())
        {
            Some(session) => ScanState::Active {
                session: session.value.to_string(),
            },
            None => ScanState::Idle,
        },
        connections: state
            .links
            .live()
            .into_iter()
            .map(|connection| ConnectionId::from(connection).into_view())
            .collect(),
        subscriptions: state.subscription_views(),
    }
}

/// Answers with the live owner's snapshot.
///
/// Reading the snapshot is asking for a BLE capability, so this is a radio entry too; every other
/// entry is a submission, and [`submit`] asks for it. Merely installing the plugin never raises a
/// dialog.
#[tauri::command]
pub async fn initialize(state: State<'_, Arc<HostState>>) -> CommandResult<StartView> {
    state.ask_permission();
    status(state).await
}

/// The same snapshot `initialize` returns, taken now.
#[tauri::command]
pub async fn status(state: State<'_, Arc<HostState>>) -> CommandResult<StartView> {
    let host = state.owner()?;
    Ok(start_view(&state, &host))
}

/// The runtime permission a radio operation needs, as the adapter's own vocabulary.
///
/// Both commands answer after the platform has spoken, so a caller decides on one word —
/// `authorized`, `denied` or `notDetermined` — and can compare it with the `scanAuthorization`
/// `initialize` reports, because it is that same enum.
///
/// This is not Tauri's ACL (which commands a webview may invoke): it is the OS runtime permission a
/// BLE stack needs, and a webview has no `PermissionsAndroid` equivalent, which is why a plugin has
/// to expose one.
#[tauri::command]
pub async fn check_permissions<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: State<'_, Arc<HostState>>,
) -> CommandResult<PermissionsView> {
    permissions(&app, &state, false).await
}

/// Requests the permission, resolving once the platform has answered.
///
/// Android raises its dialog here (and answers a definitive denial instead of asking again, because
/// the system would show nothing). Apple has no explicit request: CoreBluetooth prompts the first
/// time a central is used, so this reports the authorization the adapter already observed.
#[tauri::command]
pub async fn request_permissions<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: State<'_, Arc<HostState>>,
) -> CommandResult<PermissionsView> {
    permissions(&app, &state, true).await
}

/// The Kotlin half's `PermissionState` word as the adapter's authorization vocabulary.
///
/// `granted` and `denied` are final; both prompt states mean asking raises a dialog, which is the
/// only other thing a caller can act on.
#[cfg(target_os = "android")]
fn authorization(state: &str) -> AuthorizationState {
    match state {
        "granted" => AuthorizationState::Authorized,
        "denied" => AuthorizationState::Denied,
        "prompt" | "prompt-with-rationale" => AuthorizationState::NotDetermined,
        // Tauri's four words are its own `PermissionState`; anything else means this mapping and
        // the Kotlin half drifted, which has to be visible rather than read as "ask again".
        other => {
            tracing::warn!(
                target: "tauri_plugin_bleng::permissions",
                state = other,
                "unrecognised permission state"
            );
            AuthorizationState::NotDetermined
        }
    }
}

/// One answer for both commands.
///
/// Android asks its Kotlin half every time, so a grant made in the system settings is seen without
/// a scan. Everywhere else the answer is the authorization the adapter lane carries.
async fn permissions<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    state: &HostState,
    ask: bool,
) -> CommandResult<PermissionsView> {
    // The two commands map onto the platform's two operations here: asking and observing are what
    // this layer knows, the Android half only knows how to do each.
    #[cfg(target_os = "android")]
    let answer = if ask {
        crate::android::request_permission(app).await
    } else {
        crate::android::permission_state(app).await
    };
    #[cfg(target_os = "android")]
    if let Some(answer) = answer {
        return Ok(PermissionsView {
            state: authorization(&answer),
        });
    }
    #[cfg(not(target_os = "android"))]
    let _ = (app, ask);
    Ok(PermissionsView {
        state: state
            .adapter
            .snapshot()
            .map(|(adapter, _)| adapter.scan_authorization)
            .unwrap_or(AuthorizationState::NotDetermined),
    })
}

/// Retires the owner and reports the native resources it released.
///
/// A call that finds the owner already retired answers with the snapshot that retirement produced,
/// so a redundant call (a scene's own shutdown, then the app's exit hook) cannot turn real evidence
/// into an empty map.
#[tauri::command]
pub async fn shutdown(state: State<'_, Arc<HostState>>) -> CommandResult<ShutdownView> {
    state.retire().await
}

/// The next adapter change after `after`.
///
/// The adapter is a state, not a stream: this resolves with the latest snapshot and its version as
/// soon as the version is greater than the caller's, and otherwise waits up to `timeoutMs`. A
/// timeout is the caller's own idle bound (`bleng.timeout`), not a claim about the radio. Retirement
/// is terminal (`bleng.closed`), so a watcher can stop instead of retrying forever.
#[tauri::command]
pub async fn adapter_next(
    state: State<'_, Arc<HostState>>,
    after: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<AdapterNextView> {
    adapter_next_impl(&state, after, timeout_ms).await
}

/// The pull itself: both entries call it — the command above and `crate::adapter_next`, the
/// `AppHandle`-shaped one a Rust host uses (a webview gets a `State` from the invoke, a Rust
/// caller cannot construct one).
pub(crate) async fn adapter_next_impl(
    state: &HostState,
    after: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<AdapterNextView> {
    let budget = timeout_of(timeout_ms)?;
    let generation = state.owner_generation();
    let deadline = Instant::now() + Duration::from_millis(budget);
    loop {
        // Register before reading, so a change recorded right now is not missed:
        // `notify_waiters` only wakes waiters that are already registered.
        let notice = state.adapter.notice();
        tokio::pin!(notice);
        notice.as_mut().enable();
        // Reopen may have seeded a fresh snapshot before a parked pull runs again.
        let snapshot = state.adapter.snapshot();
        if state.is_retired() || state.owner_generation() != generation {
            return Err(Failure::shutting_down());
        }
        if let Some((adapter, version)) = snapshot
            && version > after
        {
            return Ok(AdapterNextView { adapter, version });
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Failure::lane_timeout("adapter", budget));
        }
        if tokio::time::timeout(remaining, notice.as_mut())
            .await
            .is_err()
        {
            return Err(Failure::lane_timeout("adapter", budget));
        }
    }
}
