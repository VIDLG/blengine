//! Android: the plugin's platform half.
//!
//! Tauri registers the Kotlin class in `android/` from the plugin's setup hook. That class hands
//! the platform seam its `Context`, asks for the Bluetooth permissions and reports the app's files
//! directory; the owner is assembled here, right after registration returns. A host app adds the
//! dependency and writes no bootstrap code.
//!
//! Nothing else crosses this boundary: no Kotlin command layer, no JSON. The webview calls Rust
//! commands, Rust calls the framework through `BleHubSeam`, and framework callbacks return to Rust.

use std::error::Error;
use std::path::PathBuf;
use std::sync::OnceLock;

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use tauri::plugin::PluginHandle;
use tauri::{AppHandle, Manager, Runtime};

/// The app's private files directory, as the Kotlin half reports it from `BlengPlugin.init`.
///
/// The constructor is the report point, not `Plugin.load`: Tauri may register the plugin before a
/// webview exists, and `load` is skipped in that case, while the owner is assembled as soon as
/// registration returns.
static FILES_DIR: OnceLock<PathBuf> = OnceLock::new();

/// The development receipt a scene lane reads back. Production builds write no files.
#[cfg(feature = "dev-fake-backend")]
const RECEIPT: &str = "bleng-bootstrap.txt";

/// The handle Tauri returned when it registered the Kotlin half.
///
/// The Android platform package is the one direction Rust cannot cross with a plain function
/// pointer: requesting a runtime permission is `Activity` work, and the activity belongs to the
/// Kotlin class. Rust therefore calls the Kotlin command `requestBluetoothPermissions` through this
/// handle, and the dialog is raised on the UI thread by the Kotlin side.
pub(crate) struct PermissionRequest<R: Runtime> {
    handle: PluginHandle<R>,
}

impl<R: Runtime> PermissionRequest<R> {
    pub(crate) fn new(handle: PluginHandle<R>) -> Self {
        Self { handle }
    }
}

/// Asks the Kotlin half to request the Bluetooth runtime permissions.
///
/// Called from the `initialize` command — the first thing a host asks of the radio — so merely
/// installing the plugin never raises a system dialog. The request is asynchronous and its answer
/// is not a command fact: a refusal is not an error, the backend installs regardless and reports the
/// authorization it actually has. A failure to *ask* is echoed and dropped for the same reason.
pub(crate) fn request_permissions<R: Runtime>(app: &AppHandle<R>) {
    let Some(state) = app.try_state::<PermissionRequest<R>>() else {
        return;
    };
    let handle = state.handle.clone();
    tauri::async_runtime::spawn(async move {
        match handle
            .run_mobile_plugin_async::<serde_json::Value>("requestBluetoothPermissions", ())
            .await
        {
            Ok(_) => {}
            Err(error) => tracing::warn!("cannot request Bluetooth permissions: {error:?}"),
        }
    });
}

/// The app's private files directory, once the Kotlin half has reported it.
///
/// Exposed for a host that needs it for its own evidence (the workbench's scene receipts); a
/// production host has no reason to call it.
pub fn files_dir() -> Option<PathBuf> {
    FILES_DIR.get().cloned()
}

/// Assembles the owner the Kotlin half prepared.
///
/// Called from the plugin's setup hook, after `register_android_plugin` has run the Kotlin
/// class (which is what initializes the platform seam).
pub(crate) fn install<R: Runtime>(app: &AppHandle<R>) -> Result<(), Box<dyn Error>> {
    #[cfg(feature = "dev-fake-backend")]
    if fake_lane_requested() {
        // The in-memory backend a scene lane asks for; never touches a radio.
        crate::assembled::assemble(app, crate::Backend::Fake)?;
        record("backend=fake");
        record("bootstrap=installed");
        return Ok(());
    }

    crate::assembled::assemble_android(app)?;
    #[cfg(feature = "dev-fake-backend")]
    record("bootstrap=installed");
    Ok(())
}

/// Whether the host tool asked for the in-memory backend.
///
/// The marker file is the opt-in: Android cannot set an environment variable for another app's
/// process. A read failure is "not fake" — a lane that cannot prove the opt-in must use the real
/// radio, because silently installing a fake backend in a radio run is the worse mistake.
#[cfg(feature = "dev-fake-backend")]
fn fake_lane_requested() -> bool {
    let Some(directory) = FILES_DIR.get() else {
        return false;
    };
    std::fs::read_to_string(directory.join("bleng-scene-backend"))
        .map(|value| value.trim() == "fake")
        .unwrap_or(false)
}

/// Appends one fact to the development receipt and echoes it to stderr (logcat on Android).
///
/// Development builds only: a production plugin writes no files of its own. The Kotlin half resets
/// the file before the first fact of a launch, so a previous launch cannot be read as this one.
///
/// The echo is a **verbatim data line**, not a log record: the `bleng: ` prefix is the stable
/// channel host tooling and logcat matching rely on, which is why it deliberately does not go
/// through `tracing` (a host's subscriber may format or filter it).
#[cfg(feature = "dev-fake-backend")]
pub(crate) fn record(line: &str) {
    use std::io::Write as _;

    eprintln!("bleng: {line}");
    let Some(directory) = FILES_DIR.get() else {
        return;
    };
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    if let Ok(mut file) = options.open(directory.join(RECEIPT)) {
        let _ = writeln!(file, "bleng: {line}");
    }
}

/// The Kotlin half's one call into Rust: where the app's private files live.
///
/// JNI name: `Java_dev_blengine_bleng_BlengPluginKt_noteFilesDir` — a top-level Kotlin function,
/// so the mangled name carries the file's `Kt` facade (`BlengPlugin.kt`).
/// `tools/tests/test_plugin_jni.py` derives the expected name from the Kotlin source, so renaming
/// or moving the declaration fails there instead of at plugin construction on a device.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_blengine_bleng_BlengPluginKt_noteFilesDir(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    path: JString<'_>,
) {
    let Ok(value) = env.get_string(&path) else {
        return;
    };
    let path = PathBuf::from(String::from(value));
    #[cfg(feature = "dev-fake-backend")]
    {
        // This launch's receipt starts empty; the previous one is not evidence for this run.
        let _ = std::fs::remove_file(path.join(RECEIPT));
    }
    let _ = FILES_DIR.set(path);
}
