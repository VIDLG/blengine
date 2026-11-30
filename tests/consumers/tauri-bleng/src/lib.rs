//! The Bleng Tauri app: one crate, three targets.
//!
//! The platform decides which entry runs:
//!
//! * **Desktop** (`src/main.rs`, binary `bleng-desktop-window`): the plugin assembles the owner
//!   itself (`init(Backend)`), because a desktop Rust process can create its own backend.
//! * **iOS / Android** ([`run`], the `mobile_entry_point`): the platform owns the BLE stack —
//!   CoreBluetooth needs a `CBCentralManager` created in the app's own process with the app's
//!   `Info.plist` strings, and Android needs the app's `BluetoothManager` plus its permission
//!   results — so the plugin is installed deferred (`init_deferred`), every command waits, and
//!   [`install_owner`] hands it the owner once the platform has one.
//!
//! Both halves use the **same** construction seams: the plugin is one crate with `assembled.rs`
//! / `mobile.rs`, and [`install_apple_owner`] calls the same `bleng_host::provider::backend(Apple)`
//! the macOS host calls. The samples differ in *when* the owner exists, never in how the radio
//! is built.
//!
//! The two mobile platforms differ in *who* can create the backend:
//!
//! * **iOS** — Rust can build the Apple backend itself ([`install_apple_owner`], Swift linked into
//!   the app), so `setup` installs the owner at launch.
//! * **Android** — the backend is Kotlin (`platforms/android`, `BleBackend` implemented on the
//!   Kotlin side), so the platform mints a [`BackendHandoff`](blehub::BackendHandoff) ticket,
//!   delivers the backend into it through the ordinary UniFFI binding, and calls the two JNI
//!   functions in [`android`] to have Rust take it and install the owner.

use std::sync::Arc;

use bleng_host::{BleBackend, Host};

#[cfg(target_os = "android")]
mod android;

// The mobile scene driver is the same one the desktop binary runs: one plan vocabulary, one
// executor and one pinned `data-testid` surface. Declaring it here lets the Android bootstrap
// (and the iOS workbench, via `BLENG_SCENE_PLAN`) run a plan after it installs the owner; there
// is no second runner.
#[cfg(any(target_os = "android", target_os = "ios"))]
mod scene;

/// Assembles the one owner around the backend the platform created, and hands it to the plugin.
///
/// `backend_label` is the recovery identity (`"apple"`, `"android"`), never a UI string: it is what
/// a supervisor report names when a recovery decision is attributed to this backend.
///
/// A second call is refused by the plugin rather than replacing the live owner, so a duplicated
/// platform callback is a visible error instead of two owners on one radio.
pub fn install_owner<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    backend: Arc<dyn BleBackend>,
    backend_label: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let host = tauri::async_runtime::block_on(Host::assemble_with(backend, backend_label))?;
    // The platform's answer at assembly is a fact the receipt can hold before any lane exists:
    // `start()` has already asked the backend for its adapter state. The observation lane adds
    // later changes; identical consecutive lines are collapsed by `receipt::record`.
    #[cfg(any(
        target_os = "android",
        all(any(target_os = "macos", target_os = "ios"), feature = "apple-backend")
    ))]
    {
        let state = tauri_plugin_bleng::AdapterDto::from(host.adapter_snapshot()).state;
        receipt::record(&format!("adapter={state}"));
    }
    tauri_plugin_bleng::deliver_backend(app, host)
}

/// Builds the production Apple backend and installs it.
///
/// This is the **same** constructor the macOS host runs: `Host::assemble(BackendChoice::Apple)`
/// calls `provider::backend(BackendChoice::Apple)` and hands the result to `assemble_with`, which is
/// exactly what happens here. A fix to the Apple link therefore cannot land on one platform and miss
/// the other.
///
/// macOS and iOS: on macOS `bleng-host/build.rs` builds the launcher; on iOS the app's Xcode project
/// links the same SwiftPM package (Cargo cannot build one for an iOS destination), and only the
/// final app link resolves the `@_cdecl` symbol.
#[cfg(all(any(target_os = "macos", target_os = "ios"), feature = "apple-backend"))]
pub fn install_apple_owner<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> Result<(), Box<dyn std::error::Error>> {
    let backend = bleng_host::provider::backend(bleng_host::provider::BackendChoice::Apple)
        .map_err(|error| format!("cannot build the Apple backend: {error}"))?;
    install_owner(app, backend, "apple")
}

/// The mobile entry point.
///
/// Installs the deferred plugin, then lets the platform deliver the owner:
///
/// * iOS installs it here (`setup`), because Rust can build that backend itself;
/// * Android waits for [`android::Java_dev_blengine_workbench_BlengNativeKt_blengInstallOwner`], which
///   runs after the platform constructed its Kotlin backend.
///
/// Desktop never calls this; its binary builds the window with `init(Backend)`.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // A receipt left by a previous launch must not be read as this launch's answer.
    #[cfg(any(
        all(any(target_os = "macos", target_os = "ios"), feature = "apple-backend"),
        all(target_os = "ios", feature = "dev-fake-backend")
    ))]
    {
        if let Some(path) = receipt_from_environment() {
            receipt::set_path(path);
        }
        receipt::reset();
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_bleng::init_deferred())
        .setup(|_app| {
            // Android: remember the handle now; the JNI seam that installs the owner runs later,
            // from the platform's own callback.
            #[cfg(target_os = "android")]
            android::remember_app(_app.handle().clone());

            // iOS: Rust can build the Apple backend itself, or — on a simulator, where
            // CoreBluetooth has no radio — the in-memory one a scene plan can drive.
            #[cfg(target_os = "ios")]
            {
                if install_ios_owner(_app.handle()) {
                    run_requested_scene(_app.handle());
                }
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("cannot run the Bleng Tauri app");
}

/// The receipt is the mobile lane's observable answer, so it exists only where a mobile bootstrap
/// installs an owner: Android's JNI seam, the Apple-linked iOS build, and the iOS workbench built
/// with the in-memory backend.
#[cfg(any(
    target_os = "android",
    all(any(target_os = "macos", target_os = "ios"), feature = "apple-backend"),
    all(target_os = "ios", feature = "dev-fake-backend")
))]
mod receipt {
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock};

    static PATH: OnceLock<PathBuf> = OnceLock::new();
    /// The last line written, so a fact repeated by two observers is written once.
    static LAST: Mutex<Option<String>> = Mutex::new(None);

    /// Names the receipt file. The first name wins; a later call is ignored.
    pub fn set_path(path: PathBuf) {
        let _ = PATH.set(path);
    }

    pub fn path() -> Option<&'static Path> {
        PATH.get().map(PathBuf::as_path)
    }

    /// Drops a previous launch's lines so they cannot be read as this launch's answer.
    pub fn reset() {
        *LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        if let Some(path) = path() {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Appends one fact to the receipt and echoes it to stderr (and to logcat on Android, where a
    /// native app's stderr is detached).
    ///
    /// The lines are facts, not one verdict:
    ///
    /// * `bootstrap=installed|error …` — the owner was (or was not) assembled and delivered;
    /// * `adapter=<state>` — the platform's answer about its own radio, one line per change.
    ///
    /// The file exists because the other two channels are awkward to read from a script: `simctl
    /// launch --console` does **not** receive an iOS app's stdio, and the unified log does carry it
    /// (`log show --predicate 'process == "BleHub"'` prints `[stderr] bleng: …`) but only as one
    /// localized line. Nothing is written when no path was named.
    pub fn record(line: &str) {
        eprintln!("bleng: {line}");
        {
            let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if last.as_deref() == Some(line) {
                return;
            }
            *last = Some(line.to_owned());
        }
        let Some(path) = path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            Ok(mut file) => {
                let _ = writeln!(file, "bleng: {line}");
            }
            Err(error) => eprintln!("bleng: cannot write {}: {error}", path.display()),
        }
    }
}

/// `SIMCTL_CHILD_BLENG_BOOTSTRAP_RECEIPT=Documents/…` is the iOS way to ask for a receipt: the
/// app's `HOME` is its container, so the name is joined there.
#[cfg(any(
    all(any(target_os = "macos", target_os = "ios"), feature = "apple-backend"),
    all(target_os = "ios", feature = "dev-fake-backend")
))]
fn receipt_from_environment() -> Option<std::path::PathBuf> {
    let relative = std::env::var_os("BLENG_BOOTSTRAP_RECEIPT")?;
    let home = std::env::var_os("HOME")?;
    Some(std::path::Path::new(&home).join(relative))
}

/// Records each distinct adapter state this window observes.
///
/// The adapter is a pull (`adapter_next`), not a topic: this is the same loop a front end writes,
/// and it proves the supervisor's adapter lane is live rather than that this crate called the
/// host directly. One line per *change*: a real radio reports `unknown` before `powered_on`, a
/// simulator reports nothing (no `bluetoothd`), and a phone without permissions reports its own
/// authorization answer.
#[cfg(any(target_os = "android", target_os = "ios"))]
fn observe_adapter<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    use std::sync::atomic::{AtomicBool, Ordering};

    // Registering twice would duplicate every line; the platform may call its install seam only
    // once, but this makes the invariant local instead of an assumption about the caller.
    static REGISTERED: AtomicBool = AtomicBool::new(false);
    if REGISTERED.swap(true, Ordering::SeqCst) {
        return;
    }

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut version = 0;
        let mut last = String::new();
        loop {
            match tauri_plugin_bleng::adapter_next(&app, version, Some(30_000)).await {
                Ok(next) => {
                    version = next.version;
                    let state = serde_json::to_value(&next.adapter)
                        .ok()
                        .and_then(|value| value["state"].as_str().map(str::to_owned))
                        .unwrap_or_else(|| "unreadable".to_owned());
                    let line = format!("adapter={state}");
                    if line != last {
                        last.clone_from(&line);
                        receipt::record(&line);
                    }
                }
                Err(error) if error.code == "bleng.timeout" => continue,
                Err(_) => break,
            }
        }
    });
}

/// Installs the iOS owner: the in-memory backend when the launch asks for it (a simulator has no
/// radio), otherwise the production Apple backend. Returns whether an owner was installed.
#[cfg(target_os = "ios")]
fn install_ios_owner<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> bool {
    #[cfg(feature = "dev-fake-backend")]
    {
        if std::env::var("BLENG_SCENE_BACKEND").as_deref() == Ok("fake") {
            return install_fake_owner(app);
        }
    }
    #[cfg(feature = "apple-backend")]
    {
        // The pull loop starts first: `deliver_backend` seeds the adapter lane, and its first
        // observation is the platform's own answer about its radio.
        observe_adapter(app);
        return match install_apple_owner(app) {
            Ok(()) => {
                receipt::record("bootstrap=installed");
                true
            }
            Err(error) => {
                receipt::record(&format!("bootstrap=error {error}"));
                false
            }
        };
    }
    #[cfg(not(feature = "apple-backend"))]
    {
        receipt::record(
            "bootstrap=error: no backend linked (build with apple-backend, or launch with \
             BLENG_SCENE_BACKEND=fake)",
        );
        false
    }
}

/// Installs the in-memory backend on iOS (simulator) and Android (device), for the fake scene
/// lane. The same plan files the macOS window runs, on the same pinned `data-testid` surface.
#[cfg(all(
    any(target_os = "android", target_os = "ios"),
    feature = "dev-fake-backend"
))]
pub(crate) fn install_fake_owner<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> bool {
    observe_adapter(app);
    let backend: std::sync::Arc<dyn BleBackend> =
        std::sync::Arc::new(blehub_testkit::environment::FakeBackend::new());
    match install_owner(app, backend, "test") {
        Ok(()) => {
            // The lane selection is a fact the receipt must carry: the host tool asked for the
            // in-memory backend, and a launch that silently installed a platform controller
            // instead would turn a software run into a radio one. Written first, so a reader that
            // just saw `bootstrap=` can already answer which backend it was.
            receipt::record("backend=fake");
            receipt::record("bootstrap=installed");
            true
        }
        Err(error) => {
            receipt::record(&format!("bootstrap=error {error}"));
            false
        }
    }
}

/// Runs the plan the launch named, once the owner exists.
///
/// iOS has no adb-style file push, so the host writes the plan into the app's container and
/// passes `BLENG_SCENE_PLAN` at launch; a relative name is joined with the app's `HOME`.
#[cfg(target_os = "ios")]
fn run_requested_scene<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    let Some(plan_path) = scene_plan_from_environment() else {
        return;
    };
    match scene::read_plan(&plan_path) {
        Ok(plan) => {
            let out = plan_path.with_file_name("bleng-scene-receipt.json");
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let code = scene::run(&app, &plan, &out).await;
                receipt::record(&format!(
                    "scene={} code={code}",
                    if code == 0 { "passed" } else { "failed" }
                ));
            });
        }
        Err(error) => receipt::record(&format!("scene=plan-error {error}")),
    }
}

#[cfg(target_os = "ios")]
fn scene_plan_from_environment() -> Option<std::path::PathBuf> {
    let value = std::env::var_os("BLENG_SCENE_PLAN")?;
    let path = std::path::PathBuf::from(value);
    if path.is_absolute() {
        return Some(path);
    }
    let home = std::env::var_os("HOME")?;
    Some(std::path::Path::new(&home).join(path))
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
