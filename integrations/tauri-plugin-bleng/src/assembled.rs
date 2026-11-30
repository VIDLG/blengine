//! Assembles the one BLE owner a Tauri host can build for itself.
//!
//! "For itself" is the distinction from [`crate::mobile`]: a host that can name a backend in Rust
//! (the desktop window today, and any future host that links one) assembles the owner here during
//! the plugin's setup hook. A mobile host cannot — its backend belongs to the platform — and uses
//! the deferred path instead.
//!
//! The backend choice is the app's, never the plugin's: an app that links the Swift Apple
//! backend passes [`Backend::Apple`], and a development app may pass [`Backend::Fake`] when it
//! enables the plugin's `dev-fake-backend` feature (no radio, no RF evidence). Assembly happens
//! once, during setup, and the owner then lives in the shared [`HostState`].

use std::sync::Arc;

use bleng_host::{BackendChoice, Host};
use tauri::{AppHandle, Manager, Runtime};

use crate::Backend;
use crate::host::HostState;

/// Assembles the owner and installs it as the plugin's shared state.
pub(crate) fn assemble<R: Runtime>(
    app: &AppHandle<R>,
    backend: Backend,
) -> Result<(), Box<dyn std::error::Error>> {
    let host = match backend {
        Backend::Apple => tauri::async_runtime::block_on(Host::assemble(BackendChoice::Apple)),
        #[cfg(feature = "dev-fake-backend")]
        Backend::Fake => tauri::async_runtime::block_on(Host::assemble_with(
            Arc::new(blehub_testkit::environment::FakeBackend::new()),
            "fake",
        )),
    }?;
    let state = Arc::new(HostState::new(host));
    pump_adapter(Arc::clone(&state));
    app.manage(state);
    Ok(())
}

/// Consumes the owner's adapter lane into the shared state.
///
/// The lane is opened here, so a snapshot offered between assembly and the first pull is recorded,
/// not lost. A pull reads the latest snapshot and its version; there is no topic to fan out and no
/// per-listener queue. The pump ends when the lane fails (owner retired) and never touches the
/// radio itself.
pub(crate) fn pump_adapter(state: Arc<HostState>) {
    let handoff = {
        let guard = tauri::async_runtime::block_on(state.owner());
        let Some(host) = guard.as_ref() else {
            return;
        };
        match host.begin_observe_adapter() {
            Ok(handoff) => handoff,
            Err(error) => {
                eprintln!("bleng: cannot observe the adapter: {error}");
                return;
            }
        }
    };
    tauri::async_runtime::spawn(async move {
        let delivery = handoff.delivery;
        while let Ok(snapshot) = delivery.next_event().await {
            state.adapter.track(&snapshot);
        }
    });
}
