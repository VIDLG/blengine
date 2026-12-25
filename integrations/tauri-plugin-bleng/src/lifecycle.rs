//! Owner assembly, adapter watching, graceful exit retirement, and batched-host reopening.

use std::sync::Arc;
use std::time::Duration;

use bleng::provider::BackendChoice;
use bleng::{Bleng, BlengError};
use bleng_core::{AdapterSnapshot, BackendCapabilities, BackendError, BleBackend};
use tauri::{AppHandle, Manager, Runtime};

use crate::AskPermission;
use crate::error::{Failure, FailureExt};
use crate::host::{self, HostState};

/// Maximum time `RunEvent::Exit` waits for owner shutdown before returning to the UI thread.
const EXIT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
/// Extra slack on the host recv wait so an inner `tokio::time::timeout` reply wins cleanly.
const THREAD_WAIT_GRACE: Duration = Duration::from_secs(1);

/// Retires the plugin's BLE owner on `RunEvent::Exit` with a bounded wait and without panicking
/// when plugin state is absent or when called from inside an active async runtime.
pub(crate) fn retire_on_exit<R: Runtime>(app: &AppHandle<R>) {
    let Some(state) = host::try_shared(app) else {
        return;
    };
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    tauri::async_runtime::spawn(async move {
        let outcome = tokio::time::timeout(EXIT_SHUTDOWN_TIMEOUT, state.retire()).await;
        let _ = tx.send(outcome);
    });
    match rx.recv_timeout(EXIT_SHUTDOWN_TIMEOUT + THREAD_WAIT_GRACE) {
        Ok(Ok(Ok(counts))) => {
            if let Err(remaining) = bleng::verify_resource_zero(&counts) {
                tracing::warn!(
                    target: "tauri_plugin_bleng::lifecycle",
                    nonzero_counters = remaining.len(),
                    "BLE owner still held native resources on app exit"
                );
            }
        }
        Ok(Ok(Err(error))) => {
            tracing::warn!(
                target: "tauri_plugin_bleng::lifecycle",
                code = %error.code,
                message = %error.message,
                "BLE owner shutdown on app exit reported a failure"
            );
        }
        Ok(Err(_)) | Err(_) => {
            tracing::warn!(
                target: "tauri_plugin_bleng::lifecycle",
                timeout_secs = EXIT_SHUTDOWN_TIMEOUT.as_secs(),
                "timed out waiting for BLE owner shutdown on app exit"
            );
        }
    }
}

/// Assembles and opens one BLE owner for `choice` inside `scope`.
pub(crate) async fn assemble_owner(
    choice: BackendChoice,
    scope: &bleng::ResourceScope,
) -> Result<(Arc<Bleng>, BackendCapabilities), Box<dyn std::error::Error>> {
    let backend = bleng::provider::backend(choice)?;
    Ok(open_owner(backend, scope).await?)
}

async fn open_owner(
    backend: Arc<dyn BleBackend>,
    scope: &bleng::ResourceScope,
) -> Result<(Arc<Bleng>, BackendCapabilities), BlengError> {
    let (bleng, _) = scope.open(backend, Duration::from_secs(10)).await?;
    let Some(capabilities) = bleng.capabilities() else {
        let detail = "an opened owner reported no backend capabilities".to_owned();
        return Err(rollback_owner(&bleng, detail).await);
    };
    Ok((bleng, capabilities))
}

async fn rollback_owner(bleng: &Bleng, detail: String) -> BlengError {
    let Err(error) = bleng.shutdown_checked().await else {
        return BlengError::Assembly {
            error: BackendError::BackendAssembly { detail },
        };
    };
    let failure = Failure::host(error);
    BlengError::Cleanup {
        error: BackendError::BackendCleanup {
            detail: format!("{detail}, owner rollback failed: {}", failure.message),
            platform_details: failure.platform_details.map(Box::new),
        },
    }
}

pub(crate) fn spawn_adapter_watcher(
    state: &Arc<HostState>,
    mut watch: tokio::sync::watch::Receiver<AdapterSnapshot>,
    generation: u64,
) {
    let state_watch = Arc::clone(state);
    tauri::async_runtime::spawn(async move {
        while watch.changed().await.is_ok() {
            if state_watch.owner_generation() != generation {
                break;
            }
            let snapshot = watch.borrow_and_update().clone();
            if !state_watch.track_adapter_for_generation(generation, &snapshot) {
                break;
            }
        }
    });
}

/// Installs one assembled owner as the plugin's shared state.
///
/// The adapter lane is observed before the owner moves into shared state, so any snapshot
/// offered between assembly and the first pull is recorded rather than lost.
pub(crate) fn install<R: Runtime>(
    app: &AppHandle<R>,
    bleng: Arc<Bleng>,
    capabilities: BackendCapabilities,
    ask_permission: AskPermission,
    choice: BackendChoice,
    scope: bleng::ResourceScope,
) {
    let watch = bleng.watch_adapter();
    let state = HostState::new(bleng, capabilities)
        .with_permission_ask(ask_permission)
        .with_choice(choice, scope);
    let state = Arc::new(state);
    let generation = state.owner_generation();
    spawn_adapter_watcher(&state, watch, generation);
    app.manage(state);
}

pub(crate) async fn reopen_with(
    state: &Arc<HostState>,
    make_backend: impl FnOnce(BackendChoice) -> Result<Arc<dyn BleBackend>, bleng::ProviderError>,
) -> Result<(), String> {
    let mut blocked = state.lock_reopen().await?;
    // Closed admission does not prove cleanup: wait for the old owner before reusing its scope.
    let counts = state.retire().await.map_err(|error| error.message)?;
    bleng::verify_resource_zero(&counts).map_err(|remaining| {
        format!("cannot reopen while native resources remain: {remaining:?}")
    })?;
    let (choice, scope) = state.reopen_config().ok_or_else(|| {
        "cannot reopen plugin state that was installed without a BackendChoice".to_owned()
    })?;
    let backend = make_backend(*choice).map_err(|error| {
        let reason = format!("cannot assemble reopened BLE owner: {error}");
        if matches!(
            error,
            bleng::ProviderError::Apple(BackendError::BackendCleanup { .. })
                | bleng::ProviderError::Android(BackendError::BackendCleanup { .. })
        ) {
            *blocked = Some(reason.clone());
        }
        reason
    })?;
    // Cancellation after this point can leave a candidate disposing in the background.
    // The previous owner's receipt cannot establish that the candidate reached zero.
    *blocked = Some("cannot reopen: replacement cleanup is unverified".to_owned());
    let result = async {
        let (bleng, _) = open_owner(backend, scope).await?;
        let watch = bleng.watch_adapter();
        let generation = match state.install_reopened(Arc::clone(&bleng)) {
            Ok(generation) => generation,
            Err(detail) => return Err(rollback_owner(&bleng, detail).await),
        };
        spawn_adapter_watcher(state, watch, generation);
        Ok(())
    }
    .await;
    if let Err(error) = result {
        let reason = format!("cannot assemble reopened BLE owner: {error}");
        let unverified = matches!(
            error,
            BlengError::Cleanup { .. }
                | BlengError::WorkerStopped
                | BlengError::RollbackWorkerStopped { .. }
                | BlengError::Assembly {
                    error: BackendError::BackendCleanup { .. }
                }
        );
        *blocked = unverified.then(|| reason.clone());
        return Err(reason);
    }
    *blocked = None;
    Ok(())
}
