package dev.blengine.reactnative.bridge

import android.content.Context
import android.util.Log
import com.facebook.react.bridge.ReactApplicationContext
import com.facebook.react.bridge.ReactMethod
import com.facebook.react.module.annotations.ReactModule
import com.facebook.react.turbomodule.core.interfaces.CallInvokerHolder
import dev.blengine.bleng.rust.BlengSeam
import dev.blengine.bleng.rust.CentralLifetime
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * The JNI surface of the ubrn bridge image (android/src/main/cpp/bleng_bridge.cpp).
 *
 * The symbol names derive from this exact package/object pair
 * (`Java_dev_blengine_reactnative_bridge_NativeBridge_*`), so both are part of the ABI between
 * Kotlin and the bridge. Keep this declaration in this file: a separate file makes the internal
 * object fail Kotlin's incremental visibility check when the package is symlinked into a
 * consumer's node_modules.
 *
 * There is one method, because installing JSI bindings is the only step that needs the runtime and
 * the `CallInvokerHolder`. The Rust owner's lifetime is the image's business
 * ([CentralLifetime]), not the bridge's.
 */
internal object NativeBridge {
    /**
     * Writes the two generated JSI host objects into the Hermes runtime.
     *
     * @return the image's UniFFI contract version, or `-1` when the runtime/holder is unusable.
     */
    external fun installBindings(pointer: Long, holder: CallInvokerHolder): Int
}

/**
 * Kotlin half of the ubrn (uniffi-bindgen-react-native) JSI bindings path.
 *
 * The generated JSI host objects are not TurboModules — they are raw JSI globals — so a native
 * module is needed to (a) install them into the live Hermes runtime and (b) react to engine
 * teardown. Everything else is delegated: [NativeBridge] installs, [CentralLifetime] owns the
 * retained Rust central, and the image drains it under its own bounded budget.
 *
 * The RN surface is `specs/NativeBlengBridge.ts`. RN codegen generates both the Java
 * [NativeBlengBridgeSpec] this class implements and the C++ `NativeBlengBridgeSpecJSI` provider
 * (registered by autolinking for the `NativeBlengBridge` module name) which forwards each call to
 * this module. It is created once per React engine, eagerly, when the engine starts.
 *
 * `codegenConfig.android.javaPackageName` cannot be `dev.blengine.reactnative.native` because
 * `native` is a Java reserved word, which makes the generated `package` declaration invalid Java;
 * it is `dev.blengine.reactnative.bridge` instead.
 *
 * Lifecycle:
 * - [install] is a blocking-synchronous JS method: it must run before the generated TypeScript calls
 *   each namespace's `initialize()` (which validates API checksums).
 * - [hold] receives the JS-owned Central's monotonic 64-bit `ownerId` as a canonical base-10
 *   string (`bigint.toString(10)`), parses it with [java.lang.Long.parseUnsignedLong], and tracks
 *   every retained `(ownerId -> token)` pair so multiple Centrals never overwrite or leak each
 *   other. It returns `Boolean` so RN Android TurboModule codegen dispatches synchronously.
 * - [retire] / [invalidate] retire a specific `ownerId` (or every held token on empty `ownerId` /
 *   engine teardown). Tokens are scoped to Rust's multi-slot registry, so a late teardown cannot
 *   close a newer engine's owner.
 */
@ReactModule(name = NativeBlengBridgeModule.NAME)
class NativeBlengBridgeModule(private val context: ReactApplicationContext) :
    NativeBlengBridgeSpec(context) {

    private val appContext: Context = context.applicationContext
    private val invalidated = AtomicBoolean(false)
    private val installed = AtomicBoolean(false)

    /** Serializes install, hold, retire, and invalidate so an async hold cannot outlive teardown. */
    private val lifecycleLock = Any()

    /** Map of retained `ownerId -> token` held by this engine (guarded by `lifecycleLock`). */
    private val retainedTokens = LinkedHashMap<Long, Long>()

    @Volatile
    private var platformUsable = true

    @Volatile
    private var lastContract: Int = -1

    init {
        try {
            ensurePlatformLoaded(appContext)
        } catch (error: Throwable) {
            platformUsable = false
            Log.e(TAG, "load=failed ${error.javaClass.simpleName}", error)
        }
    }

    override fun getName(): String = NAME

    /**
     * Installs the generated JSI host objects and returns the image's UniFFI contract version.
     *
     * Idempotent: repeat calls return the contract observed on the first successful install.
     * `-1` means the runtime/holder was not available or the image refused the runtime, which the
     * TypeScript bootstrap surfaces as a failed install rather than continuing.
     */
    @ReactMethod(isBlockingSynchronousMethod = true)
    override fun install(): Double = synchronized(lifecycleLock) {
        if (!platformUsable) {
            Log.w(TAG, "install skipped reason=platform-unusable")
            return -1.0
        }
        if (invalidated.get()) {
            Log.w(TAG, "install skipped reason=invalidated")
            return -1.0
        }
        if (installed.get()) {
            return lastContract.toDouble()
        }
        val holder = context.jsCallInvokerHolder
        val pointer = context.javaScriptContextHolder?.get() ?: 0L
        if (holder == null || pointer == 0L) {
            Log.w(TAG, "install skipped reason=runtime-unavailable")
            return -1.0
        }
        return try {
            val contract = NativeBridge.installBindings(pointer, holder)
            if (contract < 0) {
                Log.w(TAG, "install refused contract=$contract")
                return -1.0
            }
            lastContract = contract
            installed.set(true)
            Log.i(TAG, "install contract=$contract")
            contract.toDouble()
        } catch (error: Throwable) {
            installed.set(false)
            Log.e(TAG, "install failed ${error.javaClass.simpleName}", error)
            -1.0
        }
    }

    private fun parseOwnerId(ownerId: String): Long? {
        if (ownerId.isEmpty() || !ownerId.all { it in '0'..'9' }) {
            return null
        }
        val raw = try {
            java.lang.Long.parseUnsignedLong(ownerId, 10)
        } catch (_: NumberFormatException) {
            return null
        }
        return if (raw == 0L) null else raw
    }

    /**
     * Retains an independent native reference to the JS-owned Central by its monotonic owner id.
     *
     * Returns `Boolean` (non-void primitive) so RN Android TurboModule codegen dispatches
     * synchronously rather than via `VoidKind` `invokeAsync`, matching iOS.
     *
     * @param ownerId the 64-bit owner id as a canonical decimal string (a JS `bigint.toString(10)`).
     *   Invalid or empty input is logged and returns `false`; this method never throws into JS.
     */
    @ReactMethod(isBlockingSynchronousMethod = true)
    override fun hold(ownerId: String): Boolean {
        if (!platformUsable) {
            Log.w(TAG, "hold skipped reason=platform-unusable")
            return false
        }
        val raw = parseOwnerId(ownerId)
        if (raw == null) {
            Log.w(TAG, "hold rejected reason=invalid-owner-id ownerId=$ownerId")
            return false
        }
        val token = CentralLifetime.hold(raw)
        if (token <= 0) {
            Log.w(TAG, "hold failed ownerId=$ownerId code=$token")
            return false
        }
        val retireImmediately = synchronized(lifecycleLock) {
            if (invalidated.get()) {
                true
            } else {
                retainedTokens[raw] = token
                false
            }
        }
        if (retireImmediately) {
            Log.w(TAG, "hold retiring immediately reason=invalidated ownerId=$ownerId token=$token")
            retireToken(token, "invalidate")
            return false
        }
        Log.i(TAG, "hold ownerId=$ownerId token=$token")
        return true
    }

    /** Explicit JS-side retirement. Runs off the JS thread without holding `lifecycleLock`. */
    @ReactMethod
    override fun retire(ownerId: String) {
        val tokens: List<Long> = synchronized(lifecycleLock) {
            if (ownerId.isEmpty()) {
                val all = retainedTokens.values.toList()
                retainedTokens.clear()
                all
            } else {
                val raw = parseOwnerId(ownerId)
                if (raw == null) {
                    Log.w(TAG, "retire rejected reason=invalid-owner-id ownerId=$ownerId")
                    emptyList()
                } else {
                    val token = retainedTokens.remove(raw)
                    if (token != null) listOf(token) else emptyList()
                }
            }
        }
        if (tokens.isEmpty()) {
            Log.i(TAG, "retire skipped reason=js detail=not-held")
            return
        }
        for (token in tokens) {
            if (token > 0) {
                retireExecutor.execute {
                    retireToken(token, "js")
                }
            }
        }
    }

    /**
     * RN engine teardown. Releases `lifecycleLock` before calling into the bounded native drain
     * so teardown cannot stall a concurrent `install`/`hold` or strand TurboModuleManager.
     */
    override fun invalidate() {
        if (!invalidated.compareAndSet(false, true)) {
            return
        }
        try {
            super.invalidate()
        } catch (error: Throwable) {
            Log.e(TAG, "invalidate super=failed ${error.javaClass.simpleName}", error)
        }
        val tokens: List<Long> = synchronized(lifecycleLock) {
            val all = retainedTokens.values.toList()
            retainedTokens.clear()
            all
        }
        if (tokens.isNotEmpty()) {
            for (token in tokens) {
                if (token > 0) {
                    retireToken(token, "invalidate")
                }
            }
        } else {
            Log.i(TAG, "retire skipped reason=invalidate detail=not-held")
        }
    }

    private fun retireToken(token: Long, reason: String) {
        if (!platformUsable) {
            Log.w(TAG, "retire skipped reason=$reason detail=platform-unusable")
            return
        }
        try {
            val outcome = CentralLifetime.retire(token)
            Log.i(TAG, "retire reason=$reason token=$token outcome=$outcome")
        } catch (error: Throwable) {
            // Deliberately never rethrown: this runs inside RN's engine teardown callback.
            Log.e(TAG, "retire failed ${error.javaClass.simpleName}", error)
        }
    }

    companion object {
        /** Must equal `NativeBlengBridgeSpec.NAME`, which codegen derives from the spec registry call. */
        const val NAME = "NativeBlengBridge"

        private const val TAG = "NativeBlengBridge"

        /** The image both halves need: the Java seam's native methods and the bridge's FFI imports. */
        private const val IMAGE_LIBRARY = "bleng_ffi"

        /** This package's JSI bridge (`libbleng_bridge.so`). */
        private const val BRIDGE_LIBRARY = "bleng_bridge"

        /**
         * Bounded daemon pool so one stalled 10s explicit `retire()` never blocks retiring other
         * owners, while keeping idle thread count at 0.
         */
        private val retireExecutor = ThreadPoolExecutor(
            4,
            4,
            30L,
            TimeUnit.SECONDS,
            LinkedBlockingQueue(),
        ) { runnable ->
            Thread(runnable, "bleng-rn-retire").apply { isDaemon = true }
        }.apply { allowCoreThreadTimeOut(true) }

        @Volatile
        private var platformLoaded = false

        /**
         * Loads the image and the bridge, then hands the Java seam the app's context.
         *
         * Load order is part of the contract: the bridge's `.so` resolves its FFI imports through
         * `libbleng_ffi.so`, and `CentralLifetime`'s symbols live there too. The existing
         * lifecycle module may have performed this already; `System.loadLibrary` and
         * `BlengSeam.initialize` are idempotent, and this method runs at most once per classloader.
         */
        @Synchronized
        fun ensurePlatformLoaded(context: Context) {
            if (platformLoaded) {
                return
            }
            System.loadLibrary(IMAGE_LIBRARY)
            BlengSeam.initialize(context.applicationContext)
            System.loadLibrary(BRIDGE_LIBRARY)
            platformLoaded = true
        }
    }
}
