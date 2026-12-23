//! Android's half: the permission bridge over the Kotlin class the plugin registers.
//!
//! The bridge supplies the app's `Context` (the Kotlin constructor does that before the backend is
//! assembled) and answers the permission question its callers ask — the command pair, and the
//! submission path before an operation reaches the radio. Registration and the launch's owner
//! choice both live in [`crate::init`], because neither is platform code.
//!
//! The app's own directories come from Tauri's path API, not from Kotlin. They are a framework
//! fact, and routing them through a hand-maintained JNI symbol would put app-sandbox plumbing on
//! the platform seam's contract — the seam is `Context` + BLE, and stays that way.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::plugin::PluginHandle;
use tauri::{AppHandle, Manager, Runtime};

/// Bounded wait for one Android `requestPermissions` dialog so a clobbered Tauri callback or
/// destroyed Activity cannot lock the permission bridge forever.
const PERMISSION_DIALOG_TIMEOUT: Duration = Duration::from_secs(60);
/// Avoid per-GATT-call JNI round trips while still re-checking shortly after a revocation.
const PERMISSION_GRANT_CACHE_TTL: Duration = Duration::from_secs(5);

pub(crate) struct PermissionRequest<R: Runtime> {
    handle: PluginHandle<R>,
    /// One dialog at a time.
    asking: tokio::sync::Mutex<()>,
    /// Timestamp when `checkPermissions`/`requestPermissions` last observed `"granted"`.
    granted_at: std::sync::Mutex<Option<std::time::Instant>>,
    /// Coalesces concurrent fire-and-forget asks while one dialog is already in flight.
    in_flight: AtomicBool,
}

impl<R: Runtime> PermissionRequest<R> {
    pub(crate) fn new(handle: PluginHandle<R>) -> Self {
        Self {
            handle,
            asking: tokio::sync::Mutex::new(()),
            granted_at: std::sync::Mutex::new(None),
            in_flight: AtomicBool::new(false),
        }
    }

    fn set_granted(&self, is_granted: bool) {
        let mut slot = self
            .granted_at
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = is_granted.then(std::time::Instant::now);
    }

    fn is_recently_granted(&self) -> bool {
        let slot = self
            .granted_at
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        slot.is_some_and(|at| at.elapsed() < PERMISSION_GRANT_CACHE_TTL)
    }

    /// The state now, without asking.
    async fn state(&self) -> Option<String> {
        let state = self.call("checkPermissions").await;
        self.set_granted(state.as_deref() == Some("granted"));
        state
    }

    /// Asks for the radio permission, raising the dialog when it is not already granted.
    async fn request(&self) -> Option<String> {
        let _one_dialog = self.asking.lock().await;
        if let Some(state) = self.state().await
            && state == "granted"
        {
            return Some(state);
        }
        let result = self.call("requestPermissions").await;
        self.set_granted(result.as_deref() == Some("granted"));
        result
    }

    /// One of Tauri's generated permission commands, or `None` when the bridge cannot answer.
    async fn call(&self, command: &str) -> Option<String> {
        let fut = self
            .handle
            .run_mobile_plugin_async::<PermissionMap>(command, serde_json::json!({}));
        let answer = match tokio::time::timeout(PERMISSION_DIALOG_TIMEOUT, fut).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(error)) => {
                tracing::warn!(
                    command,
                    "the Android permission bridge cannot answer: {error:?}"
                );
                return None;
            }
            Err(_) => {
                tracing::warn!(
                    command,
                    timeout_s = PERMISSION_DIALOG_TIMEOUT.as_secs(),
                    "the Android permission bridge timed out waiting for a reply"
                );
                return None;
            }
        };
        if answer.len() != 1 {
            tracing::warn!(
                command,
                groups = answer.len(),
                "the plugin must declare exactly one permission group"
            );
            return None;
        }
        answer.into_values().next()
    }
}

type PermissionMap = std::collections::HashMap<String, String>;

pub(crate) async fn permission_state<R: Runtime>(app: &AppHandle<R>) -> Option<String> {
    let bridge = app.try_state::<Arc<PermissionRequest<R>>>()?;
    bridge.state().await
}

pub(crate) async fn request_permission<R: Runtime>(app: &AppHandle<R>) -> Option<String> {
    let bridge = app.try_state::<Arc<PermissionRequest<R>>>()?;
    bridge.request().await
}

pub(crate) fn spawn_permission_request<R: Runtime>(app: &AppHandle<R>) {
    let Some(bridge) = app.try_state::<Arc<PermissionRequest<R>>>() else {
        return;
    };
    if bridge.is_recently_granted() {
        return;
    }
    if bridge
        .in_flight
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let bridge = Arc::clone(&bridge);
    tauri::async_runtime::spawn(async move {
        // Reset flag even if the spawned task is cancelled or panics.
        struct Guard<'a, R: Runtime>(&'a PermissionRequest<R>);
        impl<R: Runtime> Drop for Guard<'_, R> {
            fn drop(&mut self) {
                self.0.in_flight.store(false, Ordering::Release);
            }
        }
        let _guard = Guard(&bridge);
        let _ = bridge.request().await;
    });
}
