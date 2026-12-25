//! The Bleng Tauri app: one crate, three targets.
//!
//! The platform decides which entry runs:
//!
//! * **Desktop** (`src/main.rs`, binary `bleng-desktop-window`): the binary parses its options and
//!   passes the owner choice to the plugin, which installs the owner during setup.
//! * **Android** ([`run`], the `mobile_entry_point`): the plugin ships the platform half itself, so
//!   this app asks for `BackendChoice::Android`. Setup registers the Kotlin class before the
//!   host constructs the selected backend. The app writes no bootstrap, Gradle or Kotlin code.
//! * **iOS** ([`run`]): with `apple-backend`, `backends/apple` creates the central in
//!   this process, using the same setup as the desktop window. Without that feature
//!   there is no radio, and a launch that sets `BLENG_SCENE_BACKEND=fake` drives the in-memory
//!   backend instead — a simulator has no radio, and the plan lane is not a radio run.

use std::error::Error;

use tauri_plugin_bleng::BackendChoice;

#[cfg(any(target_os = "ios", test))]
mod restoration;

/// The receipt contract the host tools read (one declaration: `tests/scenes/spec/receipts.json`).
///
/// The workbench is a test host, so it embeds the spec rather than repeating a lane's file names:
/// the path the device writes and the path the host reads are the same string, and a rename is one
/// diff plus a rebuild.
#[cfg(any(target_os = "android", target_os = "ios", test))]
mod contract {
    use std::collections::BTreeMap;
    use std::sync::OnceLock;

    const SPEC: &str = include_str!("../../../scenes/spec/receipts.json");

    #[derive(serde::Deserialize)]
    struct Document {
        scene_claim: String,
        lanes: BTreeMap<String, Lane>,
    }

    #[derive(serde::Deserialize)]
    struct Lane {
        plan: Option<String>,
        scene_receipt: String,
        bootstrap_receipt: Option<String>,
    }

    /// The names this app reads: the plan it is given, the evidence it publishes, the progress file
    /// it appends to. Every field is used on at least one mobile target (`plan` and
    /// `bootstrap_receipt` on Android; `scene_receipt` on both).
    #[allow(dead_code)]
    pub struct Names {
        pub scene_claim: String,
        pub plan: String,
        pub scene_receipt: String,
        pub bootstrap_receipt: String,
    }

    pub fn names() -> &'static Names {
        static NAMES: OnceLock<Names> = OnceLock::new();
        NAMES.get_or_init(|| {
            let document: Document =
                serde_json::from_str(SPEC).expect("tests/scenes/spec/receipts.json is malformed");
            let lane = &document.lanes["tauri"];
            Names {
                scene_claim: document.scene_claim,
                plan: lane.plan.clone().expect("the tauri lane declares a plan"),
                scene_receipt: lane.scene_receipt.clone(),
                bootstrap_receipt: lane
                    .bootstrap_receipt
                    .clone()
                    .expect("the tauri lane declares a bootstrap receipt"),
            }
        })
    }
}

// The mobile scene driver is the same one the desktop binary runs: one plan vocabulary, one
// executor and one pinned `data-testid` surface. Declaring it here lets the Android workbench
// (a host-pushed plan in the app data directory) and the iOS workbench (`BLENG_SCENE_PLAN`) run a
// plan after the plugin installed the owner; there is no second runner.
#[cfg(any(target_os = "android", target_os = "ios"))]
mod scene;

/// The owner this launch runs, recorded before the window exists.
///
/// An explicit flag wins; otherwise the launch's request, otherwise the build's default. The lane
/// reads `backend=` from the receipt, so the choice is written here and the assembly outcome right
/// after the app object is built ([`record_bootstrap`]). A request this build cannot parse is a
/// configuration error, not a degraded app: there is nothing to install.
pub fn launch_choice(chosen: Option<BackendChoice>) -> Result<BackendChoice, Box<dyn Error>> {
    let choice = match chosen {
        Some(choice) => choice,
        // The build's default: the real radio when it links one, otherwise the in-memory owner,
        // which is what the simulator lanes and `cargo run` need. A build with neither answers the
        // in-memory choice, so the plugin fails in setup with `NotLinked`, naming the feature.
        None => requested_owner()?.unwrap_or(if cfg!(feature = "apple-backend") {
            BackendChoice::Apple
        } else {
            BackendChoice::InMemory
        }),
    };
    // The receipt names the lane, so it records the canonical label and not the spelling used.
    receipt::record(&format!("backend={}", choice.label()));
    Ok(choice)
}

/// Records whether the plugin assembled and installed the owner.
///
/// The receipt exists so that "nothing was installed" is a fact a lane can read, instead of a
/// window that opened and then answered no command.
pub fn record_bootstrap<R: tauri::Runtime>(built: &Result<tauri::App<R>, tauri::Error>) {
    match built {
        Ok(_) => receipt::record("bootstrap=installed"),
        Err(error) => receipt::record(&format!("bootstrap=error {error}")),
    }
}

/// The owner a scene lane asked for, if any.
///
/// `BLENG_SCENE_BACKEND` is the iOS scene tool's own launch variable
/// (`tools/tauri_mobile/ios_scene.py`); its value is an owner name, so this launch resolves it with
/// the same parser the `--backend` flag uses. A name this build cannot produce fails here by name
/// instead of silently running the real radio.
fn requested_owner() -> Result<Option<BackendChoice>, Box<dyn Error>> {
    #[cfg(target_os = "ios")]
    if let Ok(name) = std::env::var("BLENG_SCENE_BACKEND") {
        return Ok(Some(BackendChoice::parse(&name)?));
    }
    Ok(None)
}

/// Routes this app's — and the plugin's and backend crates' — `tracing` records to the sink each
/// platform can show: stderr on desktop and iOS (Tauri forwards both streams to the console),
/// logcat on Android, where a native process has no usable stderr.
///
/// The library tiers only emit records; a process installs the subscriber. `RUST_LOG` overrides
/// the default (`info`). A second call (desktop `main`, then a mobile entry point) is a no-op
/// instead of a panic.
pub fn init_logging() {
    #[cfg(not(target_os = "ios"))]
    use tracing_subscriber::layer::SubscriberExt as _;
    use tracing_subscriber::util::SubscriberInitExt as _;

    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    #[cfg(target_os = "ios")]
    {
        let documents =
            std::env::var_os("HOME").map(|home| std::path::Path::new(&home).join("Documents"));
        let _ = restoration::subscriber(documents.as_deref(), filter).try_init();
    }
    #[cfg(not(target_os = "ios"))]
    let registry = tracing_subscriber::registry().with(filter);
    #[cfg(target_os = "android")]
    let _ = registry
        .with(tracing_android::layer("blengine").expect("logcat must be reachable"))
        .try_init();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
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
/// * **Android** — the plugin owns the platform half: its Kotlin class hands the seam the app's
///   `Context` and the owner is built during plugin setup. This app only runs the scene its host
///   tool left in `files/`, and records what it observes.
/// * **iOS** — this app builds the owner ([`owner`]), because Rust can build that backend itself.
///
/// Desktop never calls this; its binary builds the window with `owner(choice)`.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let context = tauri::generate_context!();
    #[cfg(target_os = "ios")]
    let ios_formal_session = start_ios_formal_identity(&context.config().identifier);
    init_logging();
    // A receipt left by a previous launch must not be read as this launch's answer.
    #[cfg(any(
        all(target_vendor = "apple", feature = "apple-backend"),
        all(target_os = "ios", feature = "dev-fake-backend")
    ))]
    {
        if let Some(path) = receipt_from_environment() {
            receipt::set_path(path);
        }
        receipt::reset();
    }

    // Android asks for the platform backend its plugin ships.
    #[cfg(target_os = "android")]
    let plugin = tauri_plugin_bleng::init(BackendChoice::Android);
    #[cfg(not(target_os = "android"))]
    let plugin = {
        let choice = match launch_choice(None) {
            Ok(choice) => choice,
            Err(error) => {
                receipt::record(&format!("bootstrap=error {error}"));
                panic!("cannot resolve the owner: {error}");
            }
        };
        tauri_plugin_bleng::init(choice)
    };

    let built = tauri::Builder::default()
        .plugin(plugin)
        .setup(move |app| {
            // A desktop build observes nothing here: the scene harness reads its own receipt.
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            let _ = app;
            // Android: the plugin installed the owner during its own setup, so this app owns the
            // whole receipt — the progress facts, the JSON verdict and the plan it is handed. The
            // directory is Tauri's app data dir, the same one the host tool pushes into and reads
            // from.
            #[cfg(target_os = "android")]
            {
                if let Ok(directory) = tauri::Manager::path(app).app_data_dir() {
                    let _ = std::fs::create_dir_all(&directory);
                    // The app owns the whole receipt on this platform: the plugin's only development
                    // job is the owner marker, which it consumes before we get here. Starting from
                    // empty is what keeps a previous launch from being read as this one's answer.
                    receipt::set_path(directory.join(&contract::names().bootstrap_receipt));
                    receipt::reset();
                    // The owner exists: the plugin's setup ran before this hook, and a failure there
                    // would have stopped the app. This is the first moment the path is known on
                    // Android, so the bootstrap fact is written here (desktop/iOS write it after
                    // `build`, where the launch supplied the path).
                    receipt::record("bootstrap=installed");
                    observe_adapter(app.handle());
                    run_scene_in(app.handle(), &directory);
                }
            }

            // iOS: the owner was installed by the plugin during setup, so the pull loop and
            // plan runner can start here (the formal-identity files were already published
            // synchronously at the top of `run()` before UIKit finished launching).
            #[cfg(target_os = "ios")]
            {
                observe_adapter(app.handle());
                run_requested_scene(app.handle(), ios_formal_session);
            }
            Ok(())
        })
        .build(context);
    // Android records `bootstrap=installed` inside its setup, where the receipt path is known;
    // everywhere else the path came from the launch, so the fact is written here.
    #[cfg(not(target_os = "android"))]
    record_bootstrap(&built);
    built
        .expect("cannot run the Bleng Tauri app")
        .run(|_app, _event| {});
}

/// The receipt is the mobile lane's observable answer: the host tool cannot read an app's stdout.
///
/// Unconditional on purpose: a desktop build without a mobile lane writes nothing (no path is ever
/// named), and keeping the module out of `cfg` keeps the app's control flow readable.
#[allow(dead_code)]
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
    /// Android does not call this: the plugin resets the same file when it starts, before the first
    /// fact of the launch.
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
    /// * `bootstrap=installed|error …` — the owner was (or was not) built and installed;
    /// * `backend=apple|fake` — which lane this launch is;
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
    all(target_vendor = "apple", feature = "apple-backend"),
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
    use std::sync::atomic::{AtomicU64, Ordering};

    // Monotonic generation supersedes any prior observer cleanly whenever `reopen(&app)` opens
    // a new BLE owner between batched scenes, avoiding an active-flag drop race during shutdown.
    static GENERATION: AtomicU64 = AtomicU64::new(0);
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut version = 0;
        let mut last = String::new();
        while GENERATION.load(Ordering::SeqCst) == generation {
            match tauri_plugin_bleng::adapter_next(&app, version, Some(30_000)).await {
                Ok(next) => {
                    if GENERATION.load(Ordering::SeqCst) != generation {
                        break;
                    }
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

// The watcher is serial. One durable claim covers a crash before publication,
// while a run-specific receipt covers older completed runs.
#[cfg(any(target_os = "android", target_os = "ios", test))]
fn claim_scene(
    plan: &std::path::Path,
    run_id: Option<&str>,
    receipt: &std::path::Path,
) -> std::io::Result<bool> {
    use std::fs;
    let Some(id) = run_id.filter(|id| !id.is_empty()) else {
        return Ok(true);
    };
    let scoped = plan.with_file_name(format!("bleng-scene-receipt-{id}.json"));
    if scoped.try_exists()? || (receipt != scoped && scene_has_run_id(receipt, id)) {
        return Ok(false);
    }
    let claim = plan.with_file_name(&contract::names().scene_claim);
    match fs::read_to_string(&claim) {
        Ok(last) if last.trim() == id => return Ok(false),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let pending = claim.with_extension("txt.tmp");
    fs::write(&pending, id)?;
    fs::rename(pending, claim)?;
    Ok(true)
}

#[cfg(any(target_os = "android", target_os = "ios", test))]
fn scene_has_run_id(path: &std::path::Path, id: &str) -> bool {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|value| value["run_id"].as_str() == Some(id))
}

#[cfg(any(target_os = "android", target_os = "ios", test))]
fn remove_current_plan(path: &std::path::Path, id: &str) {
    if scene_has_run_id(path, id) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn admit_scene(path: &std::path::Path, plan: &scene::Plan, out: &std::path::Path) -> bool {
    match claim_scene(path, plan.run_id.as_deref(), out) {
        Ok(fresh) => fresh,
        Err(error) => {
            scene::write_plan_error(
                out,
                &plan.scene,
                plan.run_id.as_deref(),
                &format!("cannot claim scene: {error}"),
            );
            false
        }
    }
}

/// Runs the plan the host tool left beside the receipt.
///
/// Watches `directory` for `bleng-scene.json`, reopening a freshly retired BLE owner between
/// scenes so a batched mobile session runs sequential independent owners in one app process.
#[cfg(any(target_os = "android", target_os = "ios"))]
fn spawn_plan_watcher<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    directory: std::path::PathBuf,
    fallback_external: Option<std::path::PathBuf>,
) {
    let names = contract::names();
    let plan_name = names.plan.clone();
    let default_receipt_name = names.scene_receipt.clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut seen_run_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut seen_order: std::collections::VecDeque<String> = std::collections::VecDeque::new();
        let mut parse_error_since: Option<std::time::Instant> = None;
        loop {
            let primary = directory.join(&plan_name);
            let plan_path = if primary.is_file() {
                Some(primary)
            } else {
                fallback_external
                    .as_ref()
                    .map(|ext| ext.join(&plan_name))
                    .filter(|candidate| candidate.is_file())
            };
            if let Some(plan_path) = plan_path {
                let target_dir = plan_path
                    .parent()
                    .unwrap_or(directory.as_path())
                    .to_path_buf();
                match scene::read_plan(&plan_path) {
                    Ok(plan) => {
                        parse_error_since = None;
                        let already_ran = plan
                            .run_id
                            .as_ref()
                            .is_some_and(|id| seen_run_ids.contains(id));
                        let out = target_dir.join(match &plan.run_id {
                            Some(id) => format!("bleng-scene-receipt-{id}.json"),
                            None => default_receipt_name.clone(),
                        });
                        if already_ran || !admit_scene(&plan_path, &plan, &out) {
                            if let Some(id) = &plan.run_id {
                                remove_current_plan(&plan_path, id);
                            }
                        } else {
                            if let Some(id) = &plan.run_id {
                                if seen_run_ids.len() >= 256
                                    && let Some(evicted) = seen_order.pop_front()
                                {
                                    seen_run_ids.remove(&evicted);
                                }
                                if seen_run_ids.insert(id.clone()) {
                                    seen_order.push_back(id.clone());
                                }
                            } else {
                                let _ = std::fs::remove_file(&plan_path);
                            }
                            if tauri_plugin_bleng::is_retired(&app) {
                                if let Err(error) = tauri_plugin_bleng::reopen(&app).await {
                                    scene::write_plan_error(
                                        &out,
                                        &plan.scene,
                                        plan.run_id.as_deref(),
                                        &error,
                                    );
                                    if let Some(id) = &plan.run_id {
                                        remove_current_plan(&plan_path, id);
                                    }
                                    continue;
                                }
                                observe_adapter(&app);
                            }
                            scene::run(&app, &plan, &out).await;
                            // Delete run-scoped plan only AFTER the receipt is published so an
                            // in-flight `devicectl device copy to` never sees the file vanish.
                            if let Some(id) = &plan.run_id {
                                remove_current_plan(&plan_path, id);
                            }
                        }
                    }
                    Err(error) => {
                        // On iOS, `devicectl device copy to` is non-atomic. Give an in-flight
                        // copy up to 1s across watcher ticks before declaring a plan error.
                        let since = *parse_error_since.get_or_insert_with(std::time::Instant::now);
                        if since.elapsed() >= std::time::Duration::from_secs(1) {
                            parse_error_since = None;
                            let parsed_run_id = std::fs::read_to_string(&plan_path)
                                .ok()
                                .and_then(|raw| {
                                    serde_json::from_str::<serde_json::Value>(&raw).ok()
                                })
                                .and_then(|v| v.get("run_id")?.as_str().map(str::to_owned))
                                .filter(|id| scene::is_valid_run_id(id));
                            let _ = std::fs::remove_file(&plan_path);
                            let receipt_name = match &parsed_run_id {
                                Some(id) => format!("bleng-scene-receipt-{id}.json"),
                                None => default_receipt_name.clone(),
                            };
                            let out = target_dir.join(&receipt_name);
                            scene::write_plan_error(&out, "plan", parsed_run_id.as_deref(), &error);
                        }
                    }
                }
            } else {
                parse_error_since = None;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    });
}

/// Runs any pre-staged plan in `directory` and continues watching for subsequent batched scenes.
#[cfg(target_os = "android")]
fn run_scene_in<R: tauri::Runtime>(app: &tauri::AppHandle<R>, directory: &std::path::Path) {
    let external = std::path::PathBuf::from(format!(
        "/sdcard/Android/data/{}/files",
        app.config().identifier
    ));
    spawn_plan_watcher(app, directory.to_path_buf(), Some(external));
}

/// Runs the plan the launch named, or watches `Documents/bleng-scene.json` when launched
/// under a formal managed identity (`--bleng-test-run-id <uuid>`).
#[cfg(target_os = "ios")]
fn run_requested_scene<R: tauri::Runtime>(app: &tauri::AppHandle<R>, formal_session: bool) {
    if let Some(plan_path) = path_from_environment("BLENG_SCENE_PLAN") {
        let scene_name = plan_path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("plan")
            .to_owned();
        let out = path_from_environment("BLENG_SCENE_RECEIPT")
            .unwrap_or_else(|| plan_path.with_file_name(&contract::names().scene_receipt));
        match scene::read_plan(&plan_path) {
            Ok(plan) => {
                if !admit_scene(&plan_path, &plan, &out) {
                    return;
                }
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    scene::run(&app, &plan, &out).await;
                });
            }
            Err(error) => {
                let parsed_run_id = std::fs::read_to_string(&plan_path)
                    .ok()
                    .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                    .and_then(|v| v.get("run_id")?.as_str().map(str::to_owned));
                scene::write_plan_error(&out, &scene_name, parsed_run_id.as_deref(), &error);
            }
        }
        return;
    }
    if !formal_session {
        return;
    }
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    spawn_plan_watcher(app, std::path::PathBuf::from(home).join("Documents"), None);
}

#[cfg(target_os = "ios")]
fn start_ios_formal_identity(bundle_id: &str) -> bool {
    let Some(run_id) = formal_identity_run_id(std::env::args()) else {
        return false;
    };
    let Some(home) = std::env::var_os("HOME") else {
        return false;
    };
    let Ok(exe) = std::env::current_exe().and_then(std::fs::canonicalize) else {
        return false;
    };
    let bundle_id = bundle_id.to_owned();
    let root = std::path::PathBuf::from(home)
        .join("Documents")
        .join("bleng-test-identity")
        .join(&run_id);
    if std::fs::create_dir_all(&root).is_err() {
        return false;
    }
    let boot_id = random_uuid_v4();
    let pid = std::process::id();
    let identity = serde_json::json!({
        "boot_id": boot_id,
        "bundle_id": bundle_id,
        "executable": exe.to_string_lossy(),
        "pid": pid,
        "run_id": run_id,
    });
    let inspection_path = root.join("native-inspection.json");
    let identity_path = root.join("native-identity.json");
    let request_path = root.join("identity-request.json");
    let sentinel = serde_json::json!({
        "challenge": serde_json::Value::Null,
        "identity": identity,
    });
    if write_json_atomic(&inspection_path, &sentinel).is_err()
        || write_json_atomic(&identity_path, &identity).is_err()
    {
        return false;
    }
    let _ = std::thread::Builder::new()
        .name("bleng-ios-identity".to_owned())
        .spawn(move || {
            let mut last_challenge: Option<String> = None;
            loop {
                if let Ok(text) = std::fs::read_to_string(&request_path)
                    && let Ok(request) = serde_json::from_str::<serde_json::Value>(&text)
                    && request.get("boot_id").and_then(|v| v.as_str()) == Some(boot_id.as_str())
                    && let Some(challenge) = request.get("challenge").and_then(|v| v.as_str())
                    && is_canonical_uuid(challenge)
                    && last_challenge.as_deref() != Some(challenge)
                {
                    let response = serde_json::json!({
                        "challenge": challenge,
                        "identity": identity,
                    });
                    if write_json_atomic(&inspection_path, &response).is_ok() {
                        last_challenge = Some(challenge.to_owned());
                    }
                }
                let delay = if last_challenge.is_some() { 250 } else { 50 };
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
        });
    true
}

#[cfg(any(target_os = "ios", test))]
#[allow(dead_code)]
fn formal_identity_run_id<I, S>(args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let items: Vec<String> = args.into_iter().map(|s| s.as_ref().to_owned()).collect();
    let flag = "--bleng-test-run-id";
    if items
        .iter()
        .any(|item| item.starts_with(&format!("{flag}=")))
    {
        return None;
    }
    let positions: Vec<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| (item == flag).then_some(idx))
        .collect();
    if positions.len() != 1 {
        return None;
    }
    let value = items.get(positions[0] + 1)?;
    is_canonical_uuid(value).then(|| value.clone())
}

#[cfg(any(target_os = "ios", test))]
#[allow(dead_code)]
fn is_canonical_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (idx, &byte) in bytes.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if byte != b'-' {
                return false;
            }
        } else if !matches!(byte, b'0'..=b'9' | b'a'..=b'f') {
            return false;
        }
    }
    true
}

#[cfg(any(target_os = "ios", test))]
#[allow(dead_code)]
fn random_uuid_v4() -> String {
    use std::io::Read as _;
    let mut bytes = [0u8; 16];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        let _ = file.read_exact(&mut bytes);
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

#[cfg(any(target_os = "ios", test))]
#[allow(dead_code)]
fn write_json_atomic(path: &std::path::Path, value: &serde_json::Value) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    let encoded = serde_json::to_vec(value).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, encoded)?;
    std::fs::rename(&tmp, path)
}

#[cfg(target_os = "ios")]
fn path_from_environment(var: &str) -> Option<std::path::PathBuf> {
    let value = std::env::var_os(var)?;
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
