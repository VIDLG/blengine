package dev.blengine.bleng

import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.ActivityCompat
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import dev.blengine.blehub.rust.BleHubSeam
import java.util.concurrent.atomic.AtomicBoolean

/**
 * The plugin's Android half: only what the platform alone can do.
 *
 * Every BLE decision — identity, filtering, the per-link lane, watchdogs, failure classification —
 * lives in the Rust backend (`platforms/android-rust`). This class hands that seam the app's
 * `Context`, reports the app's files directory, and raises the Bluetooth runtime permission dialog
 * when Rust asks for it. The owner itself is assembled by the Rust side right after this class is
 * constructed (during the plugin's setup), so a host app writes no bootstrap code.
 *
 * Tauri registers this class from Rust (`api.register_android_plugin`), which constructs it with
 * the activity. Initialization therefore happens in the constructor, **not** in [`load`]: the
 * webview may not exist yet when the plugin is registered, and `Plugin.load` is skipped in that
 * case — while the Rust side builds the backend as soon as registration returns.
 */
@TauriPlugin
class BlengPlugin(private val activity: Activity) : Plugin(activity) {
    private val asked = AtomicBoolean(false)

    init {
        // The seam keeps this context; the backend is built immediately after registration returns.
        BleHubSeam.initialize(activity.applicationContext)
        // The Rust side reads its development receipt and the fake-lane marker from here. A
        // production build compiles both out, so nothing is written.
        noteFilesDir(activity.filesDir.absolutePath)
    }

    /**
     * Requests the Bluetooth runtime permissions, called from Rust.
     *
     * Rust calls this once, from its `initialize` command — the first thing a host asks of the
     * radio. Doing it here rather than on Activity resume means adding the plugin to an app does
     * not raise a system dialog, and an app that never touches BLE never sees one. A refusal is not
     * an error: the backend installs regardless and reports the authorization it actually has.
     */
    @Command
    fun requestBluetoothPermissions(invoke: Invoke) {
        val requested = requestMissingPermissions()
        invoke.resolve(JSObject().put("requested", requested))
    }

    private fun requestMissingPermissions(): Int {
        if (!asked.compareAndSet(false, true)) {
            return 0
        }
        val missing = missingPermissions()
        if (missing.isNotEmpty()) {
            // The command runs on the plugin's JNI thread; a permission request is Activity work.
            activity.runOnUiThread {
                ActivityCompat.requestPermissions(activity, missing, PERMISSION_REQUEST)
            }
        }
        return missing.size
    }

    private fun missingPermissions(): Array<String> {
        // Below API 31 the manifest entries are install-time.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
            return emptyArray()
        }
        return PERMISSIONS.filter {
            activity.checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED
        }.toTypedArray()
    }

    private companion object {
        const val PERMISSION_REQUEST = 0x51B1
        val PERMISSIONS = arrayOf(
            Manifest.permission.BLUETOOTH_SCAN,
            Manifest.permission.BLUETOOTH_CONNECT,
        )
    }
}

/**
 * The only fact this module sends back to Rust.
 *
 * The Kotlin half holds the `Activity`, so it is the only side that can read `filesDir`; Rust needs
 * a path inside the app sandbox for the development receipt (`bleng-bootstrap.txt`) and the dev
 * fake-lane marker, and a host reaches it through `tauri_plugin_bleng::android_files_dir()`. A
 * production build compiles the receipt and the marker out, so nothing is *written* there — the
 * call still runs and stores the path, because a host may ask for it.
 *
 * Top-level, so the JNI symbol carries this file's `Kt` facade:
 * `Java_dev_blengine_bleng_BlengPluginKt_noteFilesDir`. `tools/tests/test_plugin_jni.py` pins the
 * pair: a rename on either side, or moving this declaration to another file, fails a test instead
 * of raising `UnsatisfiedLinkError` when the plugin is constructed on a phone.
 */
external fun noteFilesDir(path: String)
