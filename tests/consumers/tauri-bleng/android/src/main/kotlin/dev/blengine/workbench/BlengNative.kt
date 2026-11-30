package dev.blengine.workbench

/**
 * The two JNI entry points the Android bootstrap calls into Rust with.
 *
 * They live in a top-level file so their JNI names are stable and obvious:
 * `Java_dev_blengine_workbench_BlengNativeKt_blengBackendTicket` and
 * `…_blengInstallOwner` in `tests/consumers/tauri-bleng/src/android.rs`.
 *
 * The library is the app's own Rust image (`libbleng_tauri_lib.so`); it carries the same UniFFI
 * scaffolding as the published bindings, which is what makes a single image possible on Android.
 */

/** Mints one backend-handoff ticket and keeps the guard on the Rust side. */
external fun blengBackendTicket(): Long

/**
 * Takes the backend Kotlin already delivered for [ticket] and installs the one owner.
 *
 * @param receiptPath absolute path the bootstrap writes its receipt lines to.
 * @return `0` when the owner was installed; any other value means failure, whose reason is already
 *   in the receipt (and on stderr/logcat).
 */
external fun blengInstallOwner(ticket: Long, receiptPath: String): Int

/**
 * Installs the in-memory backend instead of the platform's radio, for the fake scene lane.
 *
 * Called when `files/bleng-scene-backend` contains `fake`; the host tool writes that marker. The
 * per-target metrics, receipt and plan driver are the production ones.
 *
 * Only linked in builds carrying `dev-fake-backend`; elsewhere the symbol is absent and the call
 * throws, which the bootstrap catches and records as `bootstrap=error`.
 *
 * @param receiptPath absolute path the bootstrap writes its receipt lines to.
 * @return `0` when the owner was installed; any other value means failure.
 */
external fun blengInstallFakeOwner(receiptPath: String): Int
