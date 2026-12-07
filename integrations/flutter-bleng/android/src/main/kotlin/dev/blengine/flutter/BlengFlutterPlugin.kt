package dev.blengine.flutter

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.Log
import dev.blengine.bleng.rust.BlengSeam
import dev.blengine.bleng.rust.CentralLifetime
import io.flutter.embedding.engine.plugins.FlutterPlugin
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import io.flutter.plugin.common.MethodChannel.MethodCallHandler
import io.flutter.plugin.common.MethodChannel.Result
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Thin lifecycle-only Android plugin for `flutter_bleng`.
 *
 * All BLE commands, GATT I/O, and observations cross directly from Dart to `libbleng_ffi.so` via
 * `dart:ffi`. This plugin exists solely to:
 * 1. Load `libbleng_ffi.so` and hand `applicationContext` to `BlengSeam.initialize(...)` before
 *    Dart constructs `Central.nativeAndroid()`.
 * 2. Retain and retire process-level `CentralLifetime` tokens keyed by `Central.ownerId()`, so
 *    engine detachment retires live native owners even if Dart teardown is interrupted.
 */
class BlengFlutterPlugin : FlutterPlugin, MethodCallHandler {

    private var channel: MethodChannel? = null
    private val detached = AtomicBoolean(false)
    private val lifecycleLock = Any()
    private val retainedTokens = LinkedHashMap<Long, Long>()

    @Volatile
    private var platformUsable = true

    override fun onAttachedToEngine(binding: FlutterPlugin.FlutterPluginBinding) {
        detached.set(false)
        try {
            ensurePlatformLoaded(binding.applicationContext)
            platformUsable = true
        } catch (error: Throwable) {
            platformUsable = false
            Log.e(TAG, "load=failed ${error.javaClass.simpleName}", error)
        }
        val methodChannel = MethodChannel(binding.binaryMessenger, CHANNEL_NAME)
        methodChannel.setMethodCallHandler(this)
        channel = methodChannel
    }

    override fun onDetachedFromEngine(binding: FlutterPlugin.FlutterPluginBinding) {
        channel?.setMethodCallHandler(null)
        channel = null
        if (!detached.compareAndSet(false, true)) {
            return
        }
        val tokens: List<Long> = synchronized(lifecycleLock) {
            val all = retainedTokens.values.toList()
            retainedTokens.clear()
            all
        }
        if (tokens.isEmpty()) {
            Log.i(TAG, "retire skipped reason=detach detail=not-held")
            return
        }
        for (token in tokens) {
            if (token > 0) {
                // Retire synchronously on engine teardown (matching RN's invalidate()) so an
                // immediate successor FlutterEngine in the same process does not race the
                // "one Android owner per process" guard.
                retireToken(token, "detach")
            }
        }
    }

    override fun onMethodCall(call: MethodCall, result: Result) {
        when (call.method) {
            "ensureReady" -> {
                result.success(platformUsable && !detached.get())
            }
            "hold" -> {
                val ownerId = call.argument<String>("ownerId") ?: ""
                result.success(hold(ownerId))
            }
            "retire" -> {
                val ownerId = call.argument<String>("ownerId") ?: ""
                retire(ownerId) {
                    mainHandler.post { result.success(null) }
                }
            }
            else -> result.notImplemented()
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

    private fun hold(ownerId: String): Boolean {
        if (!platformUsable || detached.get()) {
            Log.w(TAG, "hold skipped reason=unavailable")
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
        var supersededToken: Long? = null
        val retireImmediately = synchronized(lifecycleLock) {
            if (detached.get()) {
                true
            } else {
                supersededToken = retainedTokens.put(raw, token)
                false
            }
        }
        if (supersededToken != null && supersededToken!! > 0 && supersededToken != token) {
            retireToken(supersededToken!!, "replaced")
        }
        if (retireImmediately) {
            Log.w(TAG, "hold retiring immediately reason=detached ownerId=$ownerId token=$token")
            retireToken(token, "detach")
            return false
        }
        Log.i(TAG, "hold ownerId=$ownerId token=$token")
        return true
    }

    private fun retire(ownerId: String, onComplete: () -> Unit) {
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
        val activeTokens = tokens.filter { it > 0 }
        if (activeTokens.isEmpty()) {
            Log.i(TAG, "retire skipped reason=dart detail=not-held")
            onComplete()
            return
        }
        // Run retirement off the main thread, then resolve the Dart Future once every token
        // finishes retiring so `await lifecycle.retire(...)` is a true completion barrier.
        retireExecutor.execute {
            try {
                for (token in activeTokens) {
                    retireToken(token, "dart")
                }
            } finally {
                onComplete()
            }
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
            Log.e(TAG, "retire failed ${error.javaClass.simpleName}", error)
        }
    }

    companion object {
        const val CHANNEL_NAME = "dev.blengine.flutter/lifecycle"
        private const val TAG = "BlengFlutterPlugin"
        private const val IMAGE_LIBRARY = "bleng_ffi"
        private val mainHandler = Handler(Looper.getMainLooper())

        private val retireExecutor = ThreadPoolExecutor(
            4,
            4,
            30L,
            TimeUnit.SECONDS,
            LinkedBlockingQueue(),
        ) { runnable ->
            Thread(runnable, "bleng-flutter-retire").apply { isDaemon = true }
        }.apply { allowCoreThreadTimeOut(true) }

        @Volatile
        private var platformLoaded = false

        @Synchronized
        fun ensurePlatformLoaded(context: Context) {
            if (platformLoaded) {
                return
            }
            System.loadLibrary(IMAGE_LIBRARY)
            BlengSeam.initialize(context.applicationContext)
            platformLoaded = true
        }
    }
}
