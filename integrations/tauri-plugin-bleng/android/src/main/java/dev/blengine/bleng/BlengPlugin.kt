package dev.blengine.bleng

import android.Manifest
import android.app.Activity
import app.tauri.annotation.Permission
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Plugin
import dev.blengine.bleng.rust.BlengSeam

/**
 * The plugin's Android half: only what the platform alone can do.
 *
 * Every BLE decision — identity, filtering, the per-link lane, watchdogs, failure classification —
 * lives in the Rust backend (`backends/android`). This class hands that seam the app's
 * `Context`, and that is all: the owner is assembled by the Rust side right after this class is
 * constructed (during the plugin's setup), so a host app writes no bootstrap code.
 *
 * There is no JNI surface here: the app's directories are the framework's business, so Rust asks
 * Tauri for them (`app.path()`), and the only Kotlin→Rust direction left is the seam itself.
 *
 * Tauri registers this class from Rust (`api.register_android_plugin`), which constructs it with
 * the activity. Initialization therefore happens in the constructor, **not** in `Plugin.load`: the
 * webview may not exist yet when the plugin is registered, and `load` is skipped in that case —
 * while the Rust side builds the backend as soon as registration returns.
 *
 * Permissions are Tauri's end to end. The declaration below is the only permission code there is:
 * Tauri derives `checkPermissions` and `requestPermissions` from it, persists each answer in
 * `PluginPermStates`, and resolves the dialog through the activity. From API 31 on there is one
 * group and nothing to branch on, which is why this class names no permission command at all.
 */
@TauriPlugin(
    permissions =
        [
            Permission(
                alias = "radio",
                strings = [Manifest.permission.BLUETOOTH_SCAN, Manifest.permission.BLUETOOTH_CONNECT],
            ),
        ],
)
class BlengPlugin(activity: Activity) : Plugin(activity) {
    init {
        // The seam keeps this context; the backend is built immediately after registration returns.
        BlengSeam.initialize(activity.applicationContext)
    }
}
