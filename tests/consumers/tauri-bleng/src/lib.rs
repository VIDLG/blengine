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
//! * **iOS with the Rust CoreBluetooth backend** (`apple-rust-backend`): there is no
//!   app-provided native object to hand over — `platforms/apple-rust` creates the central in this
//!   process itself — so the plugin assembles during setup exactly as it does on desktop.
//!
//! Both halves use the **same** construction seams: the plugin is one crate with `assembled.rs`
//! / `mobile.rs`, and every Apple owner is built by `bleng_host::provider::backend(AppleRust)`,
//! the same call the macOS host makes. The samples differ in *when* the owner exists, never in
//! how the radio is built.
//!
//! The two mobile platforms differ in *who* can create the backend:
//!
//! * **iOS** — Rust can build the Apple backend itself: `platforms/apple-rust` creates the
//!   central in this process, so `apple-rust-backend` lets the plugin assemble during setup and
//!   the launch only records which lane it is looking at.
//! * **Android** — the plugin owns the platform half: its Kotlin class (`integrations/tauri-plugin-bleng/android`)
//!   hands the seam the app's context, and the owner is assembled by the plugin during setup. This
//!   app only records what it observes and can run a host-pushed scene plan.

use std::sync::Arc;

use bleng_host::{BleBackend, Host};

// The mobile scene driver is the same one the desktop binary runs: one plan vocabulary, one
// executor and one pinned `data-testid` surface. Declaring it here lets the Android workbench
// (a host-pushed plan in `files/`) and the iOS workbench (`BLENG_SCENE_PLAN`) run a plan after the
// plugin installed the owner; there is no second runner.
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
    #[cfg(all(target_vendor = "apple", feature = "apple-rust-backend"))]
    {
        let state = tauri_plugin_bleng::AdapterDto::from(host.adapter_snapshot()).state;
        receipt::record(&format!("adapter={state}"));
    }
    tauri_plugin_bleng::deliver_backend(app, host)
}

/// Routes this app's — and the plugin's and backend crates' — `tracing` records to the sink each
/// platform can show: stderr on desktop and iOS (Tauri forwards both streams to the console),
/// logcat on Android, where a native process has no usable stderr.
///
/// The library tiers only emit records; a process installs the subscriber. `RUST_LOG` overrides
/// the default (`info`). A second call (desktop `main`, then a mobile entry point) is a no-op
/// instead of a panic.
pub fn init_logging() {
    use tracing_subscriber::layer::SubscriberExt as _;
    use tracing_subscriber::util::SubscriberInitExt as _;

    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let registry = tracing_subscriber::registry().with(filter);
    #[cfg(target_os = "android")]
    let _ = registry
        .with(tracing_android::layer("blengine").expect("logcat must be reachable"))
        .try_init();
    #[cfg(not(target_os = "android"))]
    let _ = registry
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
                .with_writer(std::io::stderr),
        )
        .try_init();
}

/// The mobile entry point.
///
/// * **Android** — the plugin owns the platform half: its Kotlin class hands the seam its
///   `Context` and the owner is assembled during plugin setup. This app only runs the scene its
///   host tool left in `files/`, and records what it observes.
/// * **iOS** — installs the owner here (`setup`), because Rust can build that backend itself.
///
/// Desktop never calls this; its binary builds the window with `init(Backend)`.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    init_logging();
    // A receipt left by a previous launch must not be read as this launch's answer.
    #[cfg(any(
        all(target_vendor = "apple", feature = "apple-rust-backend"),
        all(target_os = "ios", feature = "apple-rust-backend"),
        all(target_os = "ios", feature = "dev-fake-backend")
    ))]
    {
        if let Some(path) = receipt_from_environment() {
            receipt::set_path(path);
        }
        receipt::reset();
    }

    // On iOS the Rust backend needs nothing from the app's platform code, so the plugin assembles
    // the owner in its own setup. A launch that asks for the in-memory backend keeps the deferred
    // path: a simulator has no radio, and the plan lane is not a radio run.
    #[cfg(all(target_os = "ios", feature = "apple-rust-backend"))]
    let plugin = if fake_lane_requested() {
        tauri_plugin_bleng::init_deferred()
    } else {
        tauri_plugin_bleng::init(tauri_plugin_bleng::Backend::AppleRust)
    };
    #[cfg(not(all(target_os = "ios", feature = "apple-rust-backend")))]
    let plugin = tauri_plugin_bleng::init_deferred();

    tauri::Builder::default()
        .plugin(plugin)
        .setup(|_app| {
            // Android: the plugin assembled the owner during its own setup. This app only joins the
            // receipt the plugin started and runs a host-pushed plan, if one exists.
            #[cfg(target_os = "android")]
            {
                if let Some(directory) = tauri_plugin_bleng::android_files_dir() {
                    // The same file the plugin writes `bootstrap=` facts to; this side adds the
                    // adapter lane and the scene verdict. The plugin reset it at load.
                    receipt::set_path(directory.join("bleng-bootstrap.txt"));
                    observe_adapter(_app.handle());
                    run_scene_in(_app.handle(), &directory);
                }
            }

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
/// with the in-memory or the Rust backend.
#[cfg(any(
    target_os = "android",
    all(target_vendor = "apple", feature = "apple-rust-backend"),
    all(target_os = "ios", feature = "apple-rust-backend"),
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
    ///
    /// Android does not call this: the plugin resets the same file when its Kotlin half reports
    /// the files directory, before the first fact of the launch.
    #[cfg(any(target_vendor = "apple", target_os = "ios"))]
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
    /// (`log show --predicate 'process == "BLEngine Workbench"'` prints `[stderr] bleng: …`) but only as one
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
                // One `write_all` of the whole line: `writeln!` issues a separate write for the
                // format fragments, and two observers recording at once could interleave them into
                // `adapter=unavailablebleng:`. With `O_APPEND` a single small write lands whole, so
                // the receipt stays one fact per line.
                let mut text = String::with_capacity(line.len() + 8);
                text.push_str("bleng: ");
                text.push_str(line);
                text.push('\n');
                let _ = file.write_all(text.as_bytes());
            }
            Err(error) => eprintln!("bleng: cannot write {}: {error}", path.display()),
        }
    }
}

/// `SIMCTL_CHILD_BLENG_BOOTSTRAP_RECEIPT=Documents/…` is the iOS way to ask for a receipt: the
/// app's `HOME` is its container, so the name is joined there.
#[cfg(any(
    all(target_vendor = "apple", feature = "apple-rust-backend"),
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
        if fake_lane_requested() {
            return install_fake_owner(app);
        }
    }
    // The plugin assembled this owner in its own setup, so there is nothing to install here. The
    // receipt keeps one vocabulary — `installed` means an owner exists — and `backend=apple-rust`
    // says which one, exactly as the in-memory lane says `backend=fake`.
    #[cfg(feature = "apple-rust-backend")]
    {
        // The pull loop starts first: the plugin's assembled owner seeds the adapter lane, and
        // its first observation is the platform's own answer about its radio.
        observe_adapter(app);
        receipt::record("backend=apple-rust");
        receipt::record("bootstrap=installed");
        true
    }
    #[cfg(not(feature = "apple-rust-backend"))]
    {
        receipt::record(
            "bootstrap=error: no backend linked (build with apple-rust-backend, or launch with \
             BLENG_SCENE_BACKEND=fake)",
        );
        false
    }
}

/// Whether this launch asked for the in-memory backend.
#[cfg(all(target_os = "ios", feature = "dev-fake-backend"))]
fn fake_lane_requested() -> bool {
    std::env::var("BLENG_SCENE_BACKEND").as_deref() == Ok("fake")
}

/// Installs the in-memory backend on iOS (simulator), for the fake scene lane.
///
/// Android's fake lane is the plugin's own `dev-fake-backend` path (it reads the host tool's
/// marker); this app only installs the iOS one, where the plugin's deferred path expects the host
/// to hand over an owner.
#[cfg(all(target_os = "ios", feature = "dev-fake-backend"))]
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

/// Runs the plan the host tool left beside the receipt.
///
/// Android cannot set an environment variable for the app, so the plan's presence is the opt-in:
/// `files/bleng-scene.json` runs the shared scene executor and writes
/// `files/bleng-scene-receipt.json`. That turns "an owner exists" into "a command crossed the
/// webview, the plugin, the host and the Android backend": the plan taps the dashboard's own
/// controls.
#[cfg(target_os = "android")]
fn run_scene_in<R: tauri::Runtime>(app: &tauri::AppHandle<R>, directory: &std::path::Path) {
    let plan_path = directory.join("bleng-scene.json");
    if !plan_path.is_file() {
        return;
    }
    match scene::read_plan(&plan_path) {
        Ok(plan) => {
            let out = directory.join("bleng-scene-receipt.json");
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
