use super::*;

/// Submits a read-only system inventory query. Records are not connectable capabilities; adopt a
/// key with [`adopt_peripheral`] to address one.
pub(crate) async fn begin_device_query_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    kind: DeviceQueryKind,
    services: Option<Vec<String>>,
) -> CommandResult<OperationView> {
    let services = uuids(&services.unwrap_or_default())?;
    submit_for_webview(state, owner_webview, |bleng| {
        bleng.begin_query_devices(kind, services)
    })
    .await
}

#[cfg(test)]
pub async fn begin_device_query(
    state: State<'_, Arc<HostState>>,
    kind: DeviceQueryKind,
    services: Option<Vec<String>>,
) -> CommandResult<OperationView> {
    begin_device_query_for_webview(&state, None, kind, services).await
}

/// Adopts one inventory key as an addressable peripheral.
///
/// Nothing is connected here — the returned id submits a normal `begin_connect`. The key is an
/// owner-scoped identity, so a backend that never allocated it refuses the connect.
#[tauri::command]
pub async fn adopt_peripheral(
    state: State<'_, Arc<HostState>>,
    key: String,
) -> CommandResult<PeripheralView> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    id_arg(&key, "key").map_err(|_| {
        Failure::input(
            "invalid_peripheral_key",
            "the inventory key is not a valid owner-scoped identity",
        )
    })?;
    Ok(PeripheralView { peripheral: key })
}

/// Resolves a platform identity into an addressable peripheral, without scanning.
///
/// Unlike [`adopt_peripheral`], this asks the backend whether the platform knows the identity, so it
/// settles asynchronously through `wait_operation` with `{ peripheral }` or a typed failure. Nothing
/// is connected; the returned id submits a normal `begin_connect`.
pub(crate) async fn begin_adopt_platform_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    platform_id: String,
) -> CommandResult<OperationView> {
    let trimmed = platform_id.trim();
    if trimmed.is_empty() {
        return Err(Failure::input(
            "invalid_platform_id",
            "the platform identity is empty",
        ));
    }
    if trimmed.len() > bleng_core::MAX_PLATFORM_ID_BYTES {
        return Err(Failure::input(
            "invalid_platform_id",
            format!(
                "the platform identity exceeds {} UTF-8 bytes",
                bleng_core::MAX_PLATFORM_ID_BYTES
            ),
        ));
    }
    submit_for_webview(state, owner_webview, move |bleng| {
        bleng.begin_adopt_platform(platform_id)
    })
    .await
}

#[cfg(test)]
pub async fn begin_adopt_platform(
    state: State<'_, Arc<HostState>>,
    platform_id: String,
) -> CommandResult<OperationView> {
    begin_adopt_platform_for_webview(&state, None, platform_id).await
}

/// Opens the window's companion-presence lane.
#[tauri::command]
pub async fn begin_companion_presence(state: State<'_, Arc<HostState>>) -> CommandResult<String> {
    state.ask_permission();
    let (generation, bleng) = state.owner_with_generation()?;
    let lane = bleng
        .observe_companion_presence()
        .map_err(companion_presence_submission_failure)?;
    Ok(state.set_companion_presence(generation, lane)?.to_string())
}

/// The next companion-presence transition.
#[tauri::command]
pub async fn companion_presence_next(
    state: State<'_, Arc<HostState>>,
    timeout_ms: Option<u64>,
    lane: Option<String>,
) -> CommandResult<CompanionPresence> {
    if state.is_retired() {
        return Err(Failure::shutting_down());
    }
    let expected = lane.as_deref().map(|id| id_arg(id, "lane")).transpose()?;
    let lane = state.companion_presence_lane(expected).ok_or_else(|| {
        if expected.is_some() {
            companion_presence_delivery_failure(bleng::lanes::StreamDeliveryError::Detached)
        } else {
            Failure::no_companion_presence()
        }
    })?;
    let budget = timeout_of(timeout_ms)?;
    match tokio::time::timeout(Duration::from_millis(budget), lane.next_event()).await {
        Err(_) => Err(Failure::lane_timeout("companion_presence", budget)),
        Ok(Ok(presence)) => Ok(presence),
        Ok(Err(error)) => {
            if !matches!(error, bleng::lanes::StreamDeliveryError::PullBusy) {
                state.retire_companion_presence_if(&lane);
            }
            Err(companion_presence_delivery_failure(error))
        }
    }
}

/// Detaches the window's companion-presence observation lane.
#[tauri::command]
pub async fn detach_companion_presence(
    state: State<'_, Arc<HostState>>,
    lane: Option<String>,
) -> CommandResult<()> {
    let expected = lane.as_deref().map(|id| id_arg(id, "lane")).transpose()?;
    state.detach_companion_presence(expected);
    Ok(())
}
