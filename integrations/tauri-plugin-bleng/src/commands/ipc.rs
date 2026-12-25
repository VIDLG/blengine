//! Webview-scoped Tauri IPC command entrypoints.
//!
//! Every submission, wait, cancel, and bond-progress command captures the calling
//! `tauri::Webview::label()` so a least-privilege webview (e.g. `bleng:observe-only`) cannot
//! enumerate sequential operation IDs to consume results or cancel operations owned by a
//! privileged webview.

use super::*;
use tauri::{Runtime, Webview};

#[tauri::command]
pub async fn begin_scan<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    millis: Option<u64>,
    filters: Option<ScanFilters>,
) -> CommandResult<OperationView> {
    begin_scan_for_webview(&state, Some(webview.label()), millis, filters).await
}

#[tauri::command]
pub async fn wait_scan_started<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<ScanStartedView> {
    wait_scan_started_for_webview(&state, Some(webview.label()), operation, timeout_ms).await
}

#[tauri::command]
pub async fn begin_scan_stop<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    session: Option<String>,
) -> CommandResult<OperationView> {
    begin_scan_stop_for_webview(&state, Some(webview.label()), session).await
}

#[tauri::command]
pub async fn begin_connect<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    peripheral: String,
) -> CommandResult<OperationView> {
    begin_connect_for_webview(&state, Some(webview.label()), peripheral).await
}

#[tauri::command]
pub async fn begin_auto_connect<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    peripheral: String,
) -> CommandResult<OperationView> {
    begin_auto_connect_for_webview(&state, Some(webview.label()), peripheral).await
}

#[tauri::command]
pub async fn wait_connect<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<ConnectionView> {
    wait_connect_for_webview(&state, Some(webview.label()), operation, timeout_ms).await
}

#[tauri::command]
pub async fn begin_disconnect<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    begin_disconnect_for_webview(&state, Some(webview.label()), connection).await
}

#[tauri::command]
pub async fn begin_discover_gatt<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    begin_discover_gatt_for_webview(&state, Some(webview.label()), connection).await
}

#[tauri::command]
pub async fn begin_read_characteristic<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
) -> CommandResult<OperationView> {
    begin_read_characteristic_for_webview(
        &state,
        Some(webview.label()),
        connection,
        session,
        characteristic,
    )
    .await
}

#[tauri::command]
pub async fn begin_write_characteristic<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
    value: String,
    write_type: WriteType,
) -> CommandResult<OperationView> {
    begin_write_characteristic_for_webview(
        &state,
        Some(webview.label()),
        connection,
        session,
        characteristic,
        value,
        write_type,
    )
    .await
}

#[tauri::command]
pub async fn begin_read_descriptor<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
    descriptor: String,
) -> CommandResult<OperationView> {
    begin_read_descriptor_for_webview(
        &state,
        Some(webview.label()),
        connection,
        session,
        characteristic,
        descriptor,
    )
    .await
}

#[tauri::command]
pub async fn begin_write_descriptor<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
    descriptor: String,
    value: String,
) -> CommandResult<OperationView> {
    begin_write_descriptor_for_webview(
        &state,
        Some(webview.label()),
        connection,
        session,
        characteristic,
        descriptor,
        value,
    )
    .await
}

#[tauri::command]
pub async fn begin_read_rssi<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    begin_read_rssi_for_webview(&state, Some(webview.label()), connection).await
}

#[tauri::command]
pub async fn begin_query_mtu<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    begin_query_mtu_for_webview(&state, Some(webview.label()), connection).await
}

#[tauri::command]
pub async fn begin_request_mtu<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
    mtu: u16,
) -> CommandResult<OperationView> {
    begin_request_mtu_for_webview(&state, Some(webview.label()), connection, mtu).await
}

#[tauri::command]
pub async fn begin_query_phy<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    begin_query_phy_for_webview(&state, Some(webview.label()), connection).await
}

#[tauri::command]
pub async fn begin_request_phy<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
    preference: PhyPreference,
) -> CommandResult<OperationView> {
    begin_request_phy_for_webview(&state, Some(webview.label()), connection, preference).await
}

#[tauri::command]
pub async fn begin_set_connection_priority<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
    priority: ConnectionPriority,
) -> CommandResult<OperationView> {
    begin_set_connection_priority_for_webview(&state, Some(webview.label()), connection, priority)
        .await
}

#[tauri::command]
pub async fn begin_gatt_cache_refresh<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    begin_gatt_cache_refresh_for_webview(&state, Some(webview.label()), connection).await
}

#[tauri::command]
pub async fn begin_bond<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
    pin: Option<String>,
) -> CommandResult<OperationView> {
    begin_bond_for_webview(&state, Some(webview.label()), connection, pin).await
}

#[tauri::command]
pub async fn begin_remove_bond<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
) -> CommandResult<OperationView> {
    begin_remove_bond_for_webview(&state, Some(webview.label()), connection).await
}

#[tauri::command]
pub async fn bond_next<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<BondProgressView> {
    bond_next_for_webview(&state, Some(webview.label()), operation, timeout_ms).await
}

#[tauri::command]
pub async fn begin_device_query<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    kind: DeviceQueryKind,
    services: Option<Vec<String>>,
) -> CommandResult<OperationView> {
    begin_device_query_for_webview(&state, Some(webview.label()), kind, services).await
}

#[tauri::command]
pub async fn begin_adopt_platform<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    platform_id: String,
) -> CommandResult<OperationView> {
    begin_adopt_platform_for_webview(&state, Some(webview.label()), platform_id).await
}

#[tauri::command]
pub async fn begin_subscription<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    connection: String,
    session: String,
    characteristic: String,
    mode: NotificationModeRequest,
) -> CommandResult<OperationView> {
    begin_subscription_for_webview(
        &state,
        Some(webview.label()),
        connection,
        session,
        characteristic,
        mode,
    )
    .await
}

#[tauri::command]
pub async fn wait_subscription_enabled<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<SubscriptionView> {
    wait_subscription_enabled_for_webview(&state, Some(webview.label()), operation, timeout_ms)
        .await
}

#[tauri::command]
pub async fn begin_disable_subscription<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    subscription: String,
) -> CommandResult<OperationView> {
    begin_disable_subscription_for_webview(&state, Some(webview.label()), subscription).await
}

#[tauri::command]
pub async fn wait_operation<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    operation: u64,
    timeout_ms: Option<u64>,
) -> CommandResult<serde_json::Value> {
    wait_operation_for_webview(&state, Some(webview.label()), operation, timeout_ms).await
}

#[tauri::command]
pub async fn cancel_operation<R: Runtime>(
    webview: Webview<R>,
    state: State<'_, Arc<HostState>>,
    operation: u64,
) -> CommandResult<CancelView> {
    cancel_operation_for_webview(&state, Some(webview.label()), operation).await
}
