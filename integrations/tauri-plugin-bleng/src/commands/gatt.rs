use super::*;

fn bytes_arg(value: &str) -> CommandResult<Vec<u8>> {
    base64_decode(value)
        .ok_or_else(|| Failure::input("invalid_value", "value is not canonical base64"))
}

/// Submits a discovery. The session id is new on every discovery.
pub(crate) async fn begin_discover_gatt_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    state.ask_permission();
    let bleng = state.owner()?;
    let reservation = state.reserve_submission_for_webview(&bleng, owner_webview)?;
    let handoff = bleng
        .begin_discover_gatt_lane(ConnectionId { value: connection })
        .map_err(Failure::host)?;
    let operation = reservation.commit(Submitted::DiscoverGatt {
        command: handoff.operation,
        validity: handoff.validity,
    })?;
    Ok(OperationView { operation })
}

#[cfg(test)]
pub async fn begin_discover_gatt(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    begin_discover_gatt_for_webview(&state, None, connection).await
}

/// Waits for the retained revocation of one discovery, independently of notification pulls.
#[tauri::command]
pub async fn gatt_invalidated(
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    timeout_ms: Option<u64>,
) -> CommandResult<()> {
    let connection = id_arg(&connection, "connection")?;
    let session = id_arg(&session, "session")?;
    let budget = timeout_of(timeout_ms)?;
    // As with connection_end, a retained fact is still readable after owner shutdown.
    let validity = match state.links.gatt_validity(connection, session) {
        Ok(validity) if validity.is_invalidated() => return Ok(()),
        _ if state.is_retired() => return Err(Failure::shutting_down()),
        result => result?,
    };
    tokio::time::timeout(Duration::from_millis(budget), validity.invalidated())
        .await
        .map_err(|_| Failure::lane_timeout("GATT invalidation", budget))
}

pub(crate) async fn begin_read_characteristic_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
    session: String,
    characteristic: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let session = id_arg(&session, "session")?;
    let characteristic = id_arg(&characteristic, "characteristic")?;
    submit_for_webview(state, owner_webview, |bleng| {
        bleng.begin_read_characteristic(
            ConnectionId { value: connection },
            GattSessionId { value: session },
            GattCharacteristicId {
                value: characteristic,
            },
        )
    })
    .await
}

#[cfg(test)]
pub async fn begin_read_characteristic(
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
) -> CommandResult<OperationView> {
    begin_read_characteristic_for_webview(&state, None, connection, session, characteristic).await
}

pub(crate) async fn begin_write_characteristic_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
    session: String,
    characteristic: String,
    value: String,
    write_type: WriteType,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let session = id_arg(&session, "session")?;
    let characteristic = id_arg(&characteristic, "characteristic")?;
    let bytes = bytes_arg(&value)?;
    submit_for_webview(state, owner_webview, move |bleng| {
        bleng.begin_write_characteristic(
            ConnectionId { value: connection },
            GattSessionId { value: session },
            GattCharacteristicId {
                value: characteristic,
            },
            bytes,
            write_type,
        )
    })
    .await
}

#[cfg(test)]
pub async fn begin_write_characteristic(
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
    value: String,
    write_type: WriteType,
) -> CommandResult<OperationView> {
    begin_write_characteristic_for_webview(
        &state,
        None,
        connection,
        session,
        characteristic,
        value,
        write_type,
    )
    .await
}

pub(crate) async fn begin_read_descriptor_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
    session: String,
    characteristic: String,
    descriptor: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let session = id_arg(&session, "session")?;
    let characteristic = id_arg(&characteristic, "characteristic")?;
    let descriptor = id_arg(&descriptor, "descriptor")?;
    submit_for_webview(state, owner_webview, |bleng| {
        bleng.begin_read_descriptor(
            ConnectionId { value: connection },
            GattSessionId { value: session },
            GattCharacteristicId {
                value: characteristic,
            },
            GattDescriptorId { value: descriptor },
        )
    })
    .await
}

#[cfg(test)]
pub async fn begin_read_descriptor(
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
    descriptor: String,
) -> CommandResult<OperationView> {
    begin_read_descriptor_for_webview(
        &state,
        None,
        connection,
        session,
        characteristic,
        descriptor,
    )
    .await
}

/// Submits a descriptor write.
pub(crate) async fn begin_write_descriptor_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
    session: String,
    characteristic: String,
    descriptor: String,
    value: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let session = id_arg(&session, "session")?;
    let characteristic = id_arg(&characteristic, "characteristic")?;
    let descriptor = id_arg(&descriptor, "descriptor")?;
    let bytes = bytes_arg(&value)?;
    submit_for_webview(state, owner_webview, move |bleng| {
        bleng.begin_write_descriptor(
            ConnectionId { value: connection },
            GattSessionId { value: session },
            GattCharacteristicId {
                value: characteristic,
            },
            GattDescriptorId { value: descriptor },
            bytes,
        )
    })
    .await
}

#[cfg(test)]
pub async fn begin_write_descriptor(
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
    descriptor: String,
    value: String,
) -> CommandResult<OperationView> {
    begin_write_descriptor_for_webview(
        &state,
        None,
        connection,
        session,
        characteristic,
        descriptor,
        value,
    )
    .await
}

/// Connected RSSI is a bounded request/response, not a subscription.
pub(crate) async fn begin_read_rssi_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    submit_for_webview(state, owner_webview, |bleng| {
        bleng.begin_read_rssi(ConnectionId { value: connection })
    })
    .await
}

#[cfg(test)]
pub async fn begin_read_rssi(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    begin_read_rssi_for_webview(&state, None, connection).await
}

/// Queries the link's MTU and payload limits without asking the platform to negotiate.
pub(crate) async fn begin_query_mtu_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    submit_for_webview(state, owner_webview, |bleng| {
        bleng.begin_query_mtu(ConnectionId { value: connection })
    })
    .await
}

#[cfg(test)]
pub async fn begin_query_mtu(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    begin_query_mtu_for_webview(&state, None, connection).await
}

/// The result is the platform's snapshot after the request, never an echo of `mtu`.
pub(crate) async fn begin_request_mtu_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
    mtu: u16,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    let mtu = bleng_core::validate_mtu(mtu).map_err(|failure| *failure)?;
    submit_for_webview(state, owner_webview, |bleng| {
        bleng.begin_request_mtu(ConnectionId { value: connection }, mtu)
    })
    .await
}

#[cfg(test)]
pub async fn begin_request_mtu(
    state: State<'_, Arc<HostState>>,
    connection: String,
    mtu: u16,
) -> CommandResult<OperationView> {
    begin_request_mtu_for_webview(&state, None, connection, mtu).await
}

/// Queries the link's active TX/RX PHY without asking the platform to negotiate.
pub(crate) async fn begin_query_phy_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    submit_for_webview(state, owner_webview, |bleng| {
        bleng.begin_query_phy(ConnectionId { value: connection })
    })
    .await
}

#[cfg(test)]
pub async fn begin_query_phy(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    begin_query_phy_for_webview(&state, None, connection).await
}

/// Requests a preferred TX/RX PHY; the result is the active PHY reported by the platform.
pub(crate) async fn begin_request_phy_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
    preference: PhyPreference,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    bleng_core::validate_phy_preference(&preference).map_err(|failure| *failure)?;
    submit_for_webview(state, owner_webview, |bleng| {
        bleng.begin_request_phy(ConnectionId { value: connection }, preference)
    })
    .await
}

#[cfg(test)]
pub async fn begin_request_phy(
    state: State<'_, Arc<HostState>>,
    connection: String,
    preference: PhyPreference,
) -> CommandResult<OperationView> {
    begin_request_phy_for_webview(&state, None, connection, preference).await
}

pub(crate) async fn begin_set_connection_priority_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
    priority: ConnectionPriority,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    submit_for_webview(state, owner_webview, |bleng| {
        bleng.begin_set_connection_priority(ConnectionId { value: connection }, priority)
    })
    .await
}

#[cfg(test)]
pub async fn begin_set_connection_priority(
    state: State<'_, Arc<HostState>>,
    connection: String,
    priority: ConnectionPriority,
) -> CommandResult<OperationView> {
    begin_set_connection_priority_for_webview(&state, None, connection, priority).await
}

pub(crate) async fn begin_gatt_cache_refresh_for_webview(
    state: &Arc<HostState>,
    owner_webview: Option<&str>,
    connection: String,
) -> CommandResult<OperationView> {
    let connection = id_arg(&connection, "connection")?;
    state.ask_permission();
    let bleng = state.owner()?;
    let reservation = state.reserve_submission_for_webview(&bleng, owner_webview)?;
    // A delayed refresh receipt cannot invalidate a session discovered after submission.
    let session = state.links.current_session(connection);
    let command = bleng
        .begin_refresh_gatt_cache(ConnectionId { value: connection })
        .map_err(Failure::host)?;
    let operation = reservation.commit(Submitted::RefreshGatt {
        command,
        connection,
        session,
    })?;
    Ok(OperationView { operation })
}

#[cfg(test)]
pub async fn begin_gatt_cache_refresh(
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    begin_gatt_cache_refresh_for_webview(&state, None, connection).await
}
