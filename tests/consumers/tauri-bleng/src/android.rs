//! Android's half of the deferred owner handoff.
//!
//! On iOS the app crate can build its own backend, so `setup` installs the owner. Android's
//! backend is Kotlin: `platforms/android` implements the UniFFI `BleBackend` foreign trait, and
//! only the platform can create the `BluetoothManager`, resolve permission results and own the
//! radio. So the platform drives this direction instead:
//!
//! 1. Kotlin calls [`Java_dev_blengine_workbench_BlengNativeKt_blengBackendTicket`] — Rust mints a
//!    [`BackendHandoff`] and keeps the guard, returning its ticket.
//! 2. Kotlin constructs `AndroidBleBackend` and delivers it with the ordinary UniFFI
//!    `deliverBackend(ticket, backend)` (the same ticket registry, one image).
//! 3. Kotlin calls [`Java_dev_blengine_workbench_BlengNativeKt_blengInstallOwner`] — Rust takes the
//!    backend out of the handoff, assembles the one owner and hands it to the plugin.
//!
//! Step 3 can arrive **before or after** Tauri's `setup`: Android runs the Rust app from the
//! activity's own start-up, and the activity's Kotlin code is not ordered against it. So the call
//! records its request and either installs immediately (handle present) or leaves the request for
//! `setup`, which installs it as soon as the `AppHandle` exists. No sleep-and-retry loop, and the
//! receipt is written by whichever side actually installs.
//!
//! The receipt line is written here, not in Kotlin, so there is exactly one writer per fact.
//! `Java_…` names follow the JNI convention for top-level Kotlin functions in `BlengNative.kt`
//! (class `dev.blengine.workbench.BlengNativeKt`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use blehub::BackendHandoff;
use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jint, jlong};

use crate::{install_owner, observe_adapter, receipt};

/// `0` installed, `1` failed (reason in the receipt), `2` deferred to Tauri's `setup`.
const INSTALLED: jint = 0;
const FAILED: jint = 1;
const DEFERRED: jint = 2;

/// Handoff guards that Kotlin has not claimed yet, keyed by ticket.
fn handoffs() -> &'static Mutex<HashMap<u64, BackendHandoff>> {
    static HANDOFFS: OnceLock<Mutex<HashMap<u64, BackendHandoff>>> = OnceLock::new();
    HANDOFFS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The app handle `setup` saw. Android installs the owner after `setup`, from the platform's own
/// callback, so the handle is parked here rather than passed through JNI (it is not a JNI type).
static APP: OnceLock<tauri::AppHandle> = OnceLock::new();

/// The install the platform asked for, when it arrived before the app handle existed.
///
/// Two shapes share one slot so there is still exactly one install path and one receipt writer:
/// the real platform handoff, and the in-memory backend a fake-lane launch asks for.
enum Pending {
    Platform {
        ticket: u64,
        receipt: PathBuf,
    },
    #[cfg(feature = "dev-fake-backend")]
    Fake {
        receipt: PathBuf,
    },
}

static REQUEST: Mutex<Option<Pending>> = Mutex::new(None);

pub fn remember_app(app: tauri::AppHandle) {
    if APP.set(app).is_err() {
        eprintln!("bleng: the Android app handle was already remembered");
    }
    // The platform may have asked first; `setup` is where that request is finally answered.
    let _ = install_requested();
}

/// Mints one handoff ticket for the platform's backend.
///
/// A fresh ticket per call is correct: the plugin refuses a second owner, so a duplicated platform
/// callback must fail at delivery/install rather than silently replace a live radio owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_workbench_BlengNativeKt_blengBackendTicket(
    _env: JNIEnv,
    _class: JClass,
) -> jlong {
    let handoff = BackendHandoff::new();
    let ticket = handoff.ticket();
    handoffs()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(ticket, handoff);
    ticket as jlong
}

/// Installs the one owner from the backend Kotlin already delivered for `ticket`.
///
/// Returns [`INSTALLED`] when the owner is live, [`DEFERRED`] when Tauri's `setup` has not run yet
/// (the request is remembered and answered there), and [`FAILED`] otherwise. The reason for a
/// failure is in the receipt; Kotlin only logs the answer.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_workbench_BlengNativeKt_blengInstallOwner(
    mut env: JNIEnv,
    _class: JClass,
    ticket: jlong,
    receipt_path: JString<'_>,
) -> jint {
    let path: String = match env.get_string(&receipt_path) {
        Ok(value) => value.into(),
        Err(error) => {
            eprintln!("bleng: cannot read the receipt path: {error}");
            return FAILED;
        }
    };
    receipt::set_path(PathBuf::from(&path));
    receipt::reset();

    let ticket = ticket as u64;
    *REQUEST.lock().unwrap_or_else(PoisonError::into_inner) = Some(Pending::Platform {
        ticket,
        receipt: PathBuf::from(path),
    });
    install_requested().unwrap_or(DEFERRED)
}

/// Installs the in-memory backend instead of the platform's radio, for the fake scene lane.
///
/// The host tool writes `files/bleng-scene-backend` (content `fake`) before launch; Kotlin sees it
/// and calls this instead of constructing `AndroidBleBackend`. Everything after the backend — the
/// plugin, the dashboard, the plan driver — is the production path.
///
/// Returns the same codes as [`Java_dev_blengine_workbench_BlengNativeKt_blengInstallOwner`].
///
/// Only compiled with the in-memory backend linked; a production-shaped build has no symbol, so
/// a marker left in place fails at the JNI call (caught by Kotlin's `start`) rather than silently
/// installing a fake radio.
#[cfg(feature = "dev-fake-backend")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_workbench_BlengNativeKt_blengInstallFakeOwner(
    mut env: JNIEnv,
    _class: JClass,
    receipt_path: JString<'_>,
) -> jint {
    let path: String = match env.get_string(&receipt_path) {
        Ok(value) => value.into(),
        Err(error) => {
            eprintln!("bleng: cannot read the receipt path: {error}");
            return FAILED;
        }
    };
    receipt::set_path(PathBuf::from(&path));
    receipt::reset();

    *REQUEST.lock().unwrap_or_else(PoisonError::into_inner) = Some(Pending::Fake {
        receipt: PathBuf::from(path),
    });
    install_requested().unwrap_or(DEFERRED)
}

/// Answers the pending platform request, if it and the app handle both exist.
///
/// `None` means "no request yet"; `Some(status)` is the request's answer. Taking the request out
/// before doing any work means two racing callers can never install twice.
fn install_requested() -> Option<jint> {
    let pending = {
        let mut request = REQUEST.lock().unwrap_or_else(PoisonError::into_inner);
        request.take()?
    };
    let receipt_path = match &pending {
        Pending::Platform { receipt, .. } => receipt.clone(),
        #[cfg(feature = "dev-fake-backend")]
        Pending::Fake { receipt } => receipt.clone(),
    };
    // Keep the path known even when this function is called from `setup` rather than JNI.
    receipt::set_path(receipt_path.clone());

    let Some(app) = APP.get() else {
        // Put it back: `setup` calls this again once the handle exists.
        *REQUEST.lock().unwrap_or_else(PoisonError::into_inner) = Some(pending);
        return None;
    };

    match pending {
        #[cfg(feature = "dev-fake-backend")]
        Pending::Fake { receipt } => {
            if crate::install_fake_owner(app) {
                maybe_run_scene(app, &receipt);
                Some(INSTALLED)
            } else {
                Some(FAILED)
            }
        }
        Pending::Platform { ticket, receipt } => {
            observe_adapter(app);

            let handoff = handoffs()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&ticket);
            let Some(handoff) = handoff else {
                receipt::record(&format!("bootstrap=error unknown handoff ticket {ticket}"));
                return Some(FAILED);
            };
            let backend = match handoff.take() {
                Ok(backend) => backend,
                Err(error) => {
                    receipt::record(&format!("bootstrap=error no backend delivered: {error}"));
                    return Some(FAILED);
                }
            };
            match install_owner(app, backend, "android") {
                Ok(()) => {
                    receipt::record("bootstrap=installed");
                    maybe_run_scene(app, &receipt);
                    Some(INSTALLED)
                }
                Err(error) => {
                    receipt::record(&format!("bootstrap=error {error}"));
                    Some(FAILED)
                }
            }
        }
    }
}

/// Runs a host-pushed scene plan, when the platform host left one beside the receipt.
///
/// Android cannot set an environment variable for the app, so the plan's presence is the opt-in:
/// `files/bleng-scene.json` runs the **shared** scene executor (`src/scene.rs`, same plans, same
/// `data-testid` surface) and writes `files/bleng-scene-receipt.json`. That is what turns "the
/// owner installed" into "a command crossed the webview, the plugin, the host and the Android
/// backend": the plan taps the dashboard's own controls.
fn maybe_run_scene(app: &tauri::AppHandle, receipt_path: &std::path::Path) {
    const PLAN: &str = "bleng-scene.json";
    const OUT: &str = "bleng-scene-receipt.json";

    let Some(directory) = receipt_path.parent() else {
        return;
    };
    let plan_path = directory.join(PLAN);
    if !plan_path.is_file() {
        return;
    }
    let plan = match crate::scene::read_plan(&plan_path) {
        Ok(plan) => plan,
        Err(error) => {
            receipt::record(&format!("scene=plan-error {error}"));
            return;
        }
    };
    let app = app.clone();
    let out = directory.join(OUT);
    tauri::async_runtime::spawn(async move {
        let code = crate::scene::run(&app, &plan, &out).await;
        receipt::record(&format!(
            "scene={} code={code}",
            if code == 0 { "passed" } else { "failed" }
        ));
    });
}
