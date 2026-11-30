package dev.blengine.workbench

import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import dev.blehub.android.AndroidBleBackend
import dev.blehub.deliverBackend
import java.io.File
import java.lang.ref.WeakReference
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Android's half of the deferred owner handoff.
 *
 * The Android backend is Kotlin (`platforms/android`), so Rust cannot create it. This class does
 * what `setup` does on iOS, in the same order and through the same seams:
 *
 * 1. ask for the Bluetooth runtime permissions the app declares (API 31+ only; older platforms
 *    grant them at install time),
 * 2. point the published Kotlin bindings at this app's single Rust image,
 * 3. construct the platform backend on its own looper thread (the backend confines every native
 *    callback to that thread),
 * 4. mint a handoff ticket, deliver the backend into it with the ordinary UniFFI binding,
 * 5. ask Rust to take the backend and install the one owner.
 *
 * A refusal is not a failure: the owner is still installed and the backend reports the
 * authorization it actually has, which is exactly what the dashboard and the receipt should show.
 *
 * Truth is written by Rust into the receipt (`bootstrap=…`, `adapter=…`); this class writes only
 * when it fails before Rust can, so a single writer owns each fact.
 *
 * The backend thread is created once per process and left running for the app's lifetime. A
 * recreated `Activity` must not install a second owner — the plugin refuses that by design — so
 * the whole bootstrap is guarded by an atomic flag.
 */
object BlengBootstrap {
    private const val TAG = "BlengBootstrap"
    private const val RECEIPT = "bleng-bootstrap.txt"
    private const val PERMISSION_REQUEST = 0x51B1

    /**
     * Host tool's opt-in for the in-memory backend, beside the pushed plan.
     *
     * The presence and content of this file is the lane selection, because Android cannot set an
     * environment variable for another app's process. It is read before the permission request: a
     * fake run must not show a system dialog.
     */
    private const val BACKEND_MARKER = "bleng-scene-backend"
    private const val FAKE_BACKEND = "fake"

    /** The app's own Rust image, which carries the same uniffi symbols as the published bindings. */
    private const val APP_LIBRARY = "bleng_tauri_lib"

    /** Runtime permissions (API 31+). Below 31 the manifest's install-time entries are enough. */
    private val RUNTIME_PERMISSIONS =
        arrayOf(Manifest.permission.BLUETOOTH_SCAN, Manifest.permission.BLUETOOTH_CONNECT)

    private val started = AtomicBoolean(false)

    private var activityRef: WeakReference<Activity>? = null

    @Volatile
    private var backendThread: HandlerThread? = null

    /**
     * Installs the BLE owner once the host activity exists.
     *
     * Call from [`Activity.onCreate`] **after** `super.onCreate`: the Rust side needs the
     * `AppHandle` that Tauri creates while the activity starts.
     *
     * When a runtime permission is missing the system dialog is shown and the install continues
     * from [`onRequestPermissionsResult`]; the activity must forward that callback.
     */
    fun install(activity: Activity) {
        activityRef = WeakReference(activity)
        if (wantsFakeBackend(activity)) {
            start(activity)
            return
        }
        val missing = missingPermissions(activity)
        if (missing.isEmpty()) {
            start(activity)
            return
        }
        Log.i(TAG, "requesting Bluetooth permissions: ${missing.joinToString()}")
        ActivityCompat.requestPermissions(activity, missing, PERMISSION_REQUEST)
    }

    /**
     * Continues the install after the system permission dialog.
     *
     * Denied permissions are not an error here: the owner is installed regardless so the platform
     * can answer with the authorization state it has, which the dashboard reports.
     *
     * Forward this from the activity's `onRequestPermissionsResult`.
     */
    fun onRequestPermissionsResult(requestCode: Int, grantResults: IntArray) {
        if (requestCode != PERMISSION_REQUEST) {
            return
        }
        val activity = activityRef?.get()
        if (activity == null) {
            Log.w(TAG, "permission result after the activity was gone; installing anyway")
            return
        }
        if (grantResults.any { it != PackageManager.PERMISSION_GRANTED }) {
            Log.w(TAG, "Bluetooth permission denied; the backend will report the authorization it has")
        }
        start(activity)
    }

    private fun missingPermissions(activity: Activity): Array<String> {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
            return emptyArray()
        }
        return RUNTIME_PERMISSIONS.filter {
            ContextCompat.checkSelfPermission(activity, it) != PackageManager.PERMISSION_GRANTED
        }.toTypedArray()
    }

    private fun start(activity: Activity) {
        if (!started.compareAndSet(false, true)) {
            return
        }
        val receipt = File(activity.filesDir, RECEIPT)
        try {
            // One Rust image: the AAR's Kotlin normally loads `libblehub_uniffi.so`, but this app
            // ships only `libbleng_tauri_lib.so`, which exports the same `uniffi_blehub_*` and
            // `ffi_blehub_uniffi_contract_version` symbols. The property is read on first binding
            // use, so it must be set before anything touches `dev.blehub`.
            System.setProperty("uniffi.component.blehub.libraryOverride", APP_LIBRARY)
            System.loadLibrary(APP_LIBRARY)

            if (wantsFakeBackend(activity)) {
                // No radio, no platform backend: Rust builds the in-memory one through the same
                // `install_owner` seam, and the receipt/plan driver are unchanged.
                when (val status = blengInstallFakeOwner(receipt.absolutePath)) {
                    0 -> Unit
                    2 -> Log.i(TAG, "fake owner install deferred to the Tauri setup")
                    else -> Log.e(
                        TAG,
                        "fake owner install failed with status $status; see the receipt and logcat",
                    )
                }
                return
            }

            val thread = HandlerThread("$TAG-backend").also { it.start() }
            backendThread = thread
            val backend = AndroidBleBackend(activity.applicationContext, Handler(thread.looper))

            val ticket = blengBackendTicket()
            deliverBackend(ticket.toULong(), backend)
            val status = blengInstallOwner(ticket, receipt.absolutePath)
            when (status) {
                0 -> Unit
                // The platform asked before Tauri's setup ran; Rust answers the request there.
                2 -> Log.i(TAG, "owner install deferred to the Tauri setup")
                else -> Log.e(
                    TAG,
                    "owner install failed with status $status; see the receipt and logcat",
                )
            }
        } catch (error: Throwable) {
            Log.e(TAG, "bootstrap failed", error)
            writeReceipt(receipt, "bootstrap=error ${error.message ?: error.javaClass.name}")
        }
    }

    /**
     * Whether the host tool asked for the in-memory backend.
     *
     * A read failure is "not fake": a lane that cannot prove the opt-in must use the real radio,
     * because silently installing a fake backend in a radio run would be the worse mistake.
     */
    private fun wantsFakeBackend(activity: Activity): Boolean = runCatching {
        File(activity.filesDir, BACKEND_MARKER).takeIf { it.isFile }
            ?.readText()?.trim() == FAKE_BACKEND
    }.getOrDefault(false)

    /**
     * Writes a receipt line when the failure happened before Rust could record it.
     *
     * Appends, like the Rust writer, so a partially written receipt still tells the whole story.
     */
    private fun writeReceipt(receipt: File, line: String) {
        runCatching {
            receipt.parentFile?.mkdirs()
            receipt.appendText("bleng: $line\n")
        }
    }
}
