package dev.blengine.reactnative.bleng

import android.content.Context
import android.os.SystemClock
import android.util.Log
import dev.blehub.BluetoothUuid
import dev.blehub.DeviceQueryKind
import dev.blehub.NotificationModeRequest
import dev.blehub.ScanOptions
import dev.bleng_supervisor.ForeignAdapterControlBeginResult
import dev.bleng_supervisor.ForeignCompanionAssociationBeginResult
import dev.bleng_supervisor.ForeignCompanionPresenceBeginResult
import dev.bleng_supervisor.ForeignAdapterObservationBeginResult
import dev.bleng_supervisor.ForeignDeviceQueryBeginResult
import dev.bleng_supervisor.ForeignOwnerClose
import dev.bleng_supervisor.ForeignOwnerContext
import dev.bleng_supervisor.ForeignOwnerStart
import dev.bleng_supervisor.ForeignPeripheralAdoptResult
import dev.bleng_supervisor.ForeignPlatformAdoptBeginResult
import dev.bleng_supervisor.ForeignRecoveryLink
import dev.bleng_supervisor.ForeignRecoveryPolicyConfig
import dev.bleng_supervisor.ForeignRecoveryTarget
import dev.bleng_supervisor.ForeignResourceCount
import dev.bleng_supervisor.ForeignScanBeginResult
import dev.bleng_supervisor.ForeignScanOptions
import dev.bleng_supervisor.ForeignSupervisorConfig
import dev.bleng_supervisor.Supervisor
import dev.blengine.blehub.rust.BleHubSeam
import java.util.UUID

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

// The image this package ships (`libbleng_uniffi.so`). The platform crate's Java seam is a set of
// native methods in it, so it must be loaded before the first seam call.
private const val IMAGE_LIBRARY = "bleng_uniffi"

/**
 * One Rust-supervised Android owner.
 *
 * The backend is Rust (`platforms/android-rust`), so this class builds no backend, starts no
 * looper and drains no events: it hands the platform crate the app's context through its Java
 * seam and asks the image to assemble the owner (`Supervisor.nativeAndroid`). Everything the
 * supervisor exposes is the same interface it exposed with a foreign session factory.
 */
class AndroidRustSupervisorOwner(
    context: Context,
    recoveryTarget: ForeignRecoveryTarget? = null,
    oldLink: ForeignRecoveryLink? = null,
    expectedOldOperationIds: List<String> = emptyList(),
    allowCentralRecreation: Boolean = false,
    allowFreshOwner: Boolean = true,
    /**
     * How the supervisor is assembled. Production passes nothing, and the image builds the
     * supervisor around the Rust Android backend (`Supervisor.nativeAndroid`). A test may pass a
     * supervisor over its own foreign session factory, which is how the synthetic scan harness
     * exercises the bridge without a radio.
     */
    supervisorFactory: ((ForeignSupervisorConfig) -> Supervisor)? = null,
) {
    private val supervisor: Supervisor

    init {
        val initialContext = ForeignOwnerContext(
            ownerId = UUID.randomUUID().toString(),
            backendId = UUID.randomUUID().toString(),
            ownerGeneration = 1uL,
            recoveryAttempt = 1uL,
        )
        val config = ForeignSupervisorConfig(
            recovery = ForeignRecoveryPolicyConfig(
                initialContext = initialContext,
                oldLink = oldLink,
                expectedOldOperationIds = expectedOldOperationIds,
                allowCentralRecreation = allowCentralRecreation,
                allowFreshOwner = allowFreshOwner,
            ),
            recoveryTarget = recoveryTarget,
        )
        traceClosePhase("owner.callbackSeam.enter")
        // The seam is a `native` method on the platform crate's class, so the image that exports it
        // must be loaded **before** the first call — the class cannot load its own library. The
        // UniFFI bindings would load the same image lazily at their first binding object, which is
        // after this point, so naming it here is what makes the order explicit.
        System.loadLibrary(IMAGE_LIBRARY)
        // The platform crate borrows the app's context and owns the scanner; the seam caches the
        // class and context per process, and initialization is idempotent. Without it the backend
        // fails closed at assembly instead of looking initialized.
        BleHubSeam.initialize(context.applicationContext)
        supervisor = supervisorFactory?.invoke(config) ?: Supervisor.nativeAndroid(config)
    }

    suspend fun start(): ForeignOwnerStart {
        traceClosePhase("probe.rustStart.enter")
        try {
            val started = supervisor.start()
            traceClosePhase("probe.rustStart.return")
            return started
        } catch (error: Throwable) {
            traceClosePhase("probe.rustStart.fail")
            throw error
        }
    }

    suspend fun close(): List<ForeignResourceCount> = supervisor.shutdown()

    suspend fun closeResult(): ForeignOwnerClose {
        traceClosePhase("rust.closeResult.enter")
        try {
            val receipt = supervisor.shutdownView()
            traceClosePhase("rust.closeResult.return")
            return receipt
        } catch (error: Throwable) {
            traceClosePhase("rust.closeResult.fail")
            throw error
        }
    }

    fun beginScanView(context: ForeignOwnerContext, options: ForeignScanOptions): ForeignScanBeginResult =
        supervisor.beginScanView(context, options)

    fun beginObserveAdapterView(context: ForeignOwnerContext): ForeignAdapterObservationBeginResult =
        supervisor.beginObserveAdapterView(context)

    fun beginObserveCompanionPresenceView(
        context: ForeignOwnerContext,
    ): ForeignCompanionPresenceBeginResult =
        supervisor.beginObserveCompanionPresenceView(context)

    fun beginSetAdapterEnabledView(
        context: ForeignOwnerContext,
        enabled: Boolean,
    ): ForeignAdapterControlBeginResult =
        supervisor.beginSetAdapterEnabledView(context, enabled)

    fun beginAssociateCompanionView(
        context: ForeignOwnerContext,
        serviceUuids: List<String>,
        displayName: String?,
        deviceProfile: String?,
        notifyOnDeviceNearby: Boolean,
    ): ForeignCompanionAssociationBeginResult =
        supervisor.beginAssociateCompanionView(
            context,
            serviceUuids,
            displayName,
            deviceProfile,
            notifyOnDeviceNearby,
        )

    fun beginQueryDevicesView(
        context: ForeignOwnerContext,
        kind: DeviceQueryKind,
        serviceUuids: List<String>,
    ): ForeignDeviceQueryBeginResult =
        supervisor.beginQueryDevicesView(context, kind, serviceUuids)

    fun beginAdoptPlatformView(
        context: ForeignOwnerContext,
        platformId: String,
    ): ForeignPlatformAdoptBeginResult =
        supervisor.beginAdoptPlatformView(context, platformId)

    fun adoptPeripheral(context: ForeignOwnerContext, key: String): ForeignPeripheralAdoptResult =
        supervisor.adoptPeripheral(context, key)

    companion object {
        /** Maps host/provider facts into the validated Rust recovery target. */
        fun recoveryTarget(
            serviceUuid: String,
            characteristicUuid: String,
            expectedValue: ByteArray,
            scanNamePrefix: String? = null,
        ): ForeignRecoveryTarget = ForeignRecoveryTarget(
            scanOptions = ScanOptions(
                serviceUuids = listOf(BluetoothUuid(serviceUuid)),
                namePrefix = scanNamePrefix,
                exactName = null,
                companyId = null,
                minRssi = null,
                manufacturerData = null,
                allowDuplicates = false, android = null
            ),
            serviceUuid = BluetoothUuid(serviceUuid),
            characteristicUuid = BluetoothUuid(characteristicUuid),
            notificationMode = NotificationModeRequest.PLATFORM_DEFAULT,
            expectedValue = expectedValue,
        )
    }
}
