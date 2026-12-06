package dev.blengine.reactnative.bleng

import android.content.Context
import android.os.SystemClock
import android.util.Log
import dev.bleng_core.BluetoothUuid
import dev.bleng_core.DeviceQueryKind
import dev.bleng_core.ScanOptions
import dev.bleng_ffi.Central
import dev.bleng_ffi.CentralAdapterObservation
import dev.bleng_ffi.CentralCompanionPresenceObservation
import dev.bleng_ffi.CentralDeviceQuery
import dev.bleng_ffi.CentralPeripheral
import dev.bleng_ffi.CentralPlatformAdoption
import dev.bleng_ffi.CentralScan
import dev.bleng_ffi.ForeignOwnerClose
import dev.bleng_ffi.ForeignOwnerStart
import dev.bleng_ffi.ForeignResourceCount
import dev.blengine.bleng.rust.BlengSeam

/** Fixed lifecycle phases only; successful Start is a positive control for this gated Close log channel. */
internal fun traceClosePhase(phase: String) {
    if (!Log.isLoggable("BleHubBlengClose", Log.DEBUG)) return
    val thread = Thread.currentThread()
    Log.d(
        "BleHubBlengClose",
        "phase=$phase elapsedRealtimeNanos=${SystemClock.elapsedRealtimeNanos()} " +
                "threadId=${thread.id} threadName=${thread.name}",
    )
}

// One Rust-backed Android Central owner.
//
// The backend is Rust (`backends/android`), so this class builds no backend, starts no
// looper and drains no events: it asks the image to assemble the owner
// (`Central.nativeAndroid`) and forwards the central's capability surface. The process-level
// platform steps — loading this image and handing the Java seam the app's context — are performed
// once by [initializePlatform] (the ubrn bridge's `NativeBlengBridgeModule` does the same from the
// RN engine).
class AndroidRustCentralOwner {
    private val central: Central

    init {
        traceClosePhase("owner.callbackSeam.enter")
        central = Central.nativeAndroid()
    }

    fun ownerId(): ULong = central.ownerId()

    suspend fun start(): ForeignOwnerStart {
        traceClosePhase("probe.rustStart.enter")
        try {
            val started = central.start()
            traceClosePhase("probe.rustStart.return")
            return started
        } catch (error: Throwable) {
            traceClosePhase("probe.rustStart.fail")
            throw error
        }
    }

    suspend fun close(): List<ForeignResourceCount> = central.shutdown()

    suspend fun closeResult(): ForeignOwnerClose {
        traceClosePhase("rust.closeResult.enter")
        try {
            val receipt = central.shutdownReceipt()
            traceClosePhase("rust.closeResult.return")
            return receipt
        } catch (error: Throwable) {
            traceClosePhase("rust.closeResult.fail")
            throw error
        }
    }

    fun beginScan(options: ScanOptions): CentralScan =
        central.beginScan(options)

    fun beginObserveAdapter(): CentralAdapterObservation =
        central.beginObserveAdapter()

    fun beginObserveCompanionPresence(): CentralCompanionPresenceObservation =
        central.beginObserveCompanionPresence()

    fun beginQueryDevices(
        kind: DeviceQueryKind,
        serviceUuids: List<BluetoothUuid>,
    ): CentralDeviceQuery =
        central.beginQueryDevices(kind, serviceUuids)

    fun beginAdoptPlatform(platformId: String): CentralPlatformAdoption =
        central.beginAdoptPlatform(platformId)

    fun adoptPeripheral(key: String): CentralPeripheral =
        central.adoptPeripheral(key)

    companion object {
        /** The image this package ships; the Rust backend and the Java seam's native methods live in it. */
        private const val IMAGE_LIBRARY = "bleng_ffi"

        /**
         * Loads the image and hands the Java seam the app's context.
         *
         * Idempotent. The ubrn bridge does the same from [dev.blengine.reactnative.bridge.NativeBlengBridgeModule];
         * a native test that constructs an owner directly (no RN engine) calls this once with its
         * instrumentation context.
         */
        @Synchronized
        fun initializePlatform(context: Context) {
            System.loadLibrary(IMAGE_LIBRARY)
            BlengSeam.initialize(context.applicationContext)
        }
    }
}
