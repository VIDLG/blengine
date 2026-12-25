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
import java.util.concurrent.atomic.AtomicInteger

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
    private val lifecycleLock = Object()
    private val retainedTokens = LinkedHashMap<Long, Long>()
    private var activeIsolateSession: String? = null
    private var activeRetirements = 0
    private val pendingReadyResults = ArrayList<Result>()

    @Volatile
    private var platformUsable = true

    override fun onAttachedToEngine(binding: FlutterPlugin.FlutterPluginBinding) {
        synchronized(lifecycleLock) {
            detached.set(false)
        }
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
        val (activeTokens, abandonedWaiters) = synchronized(lifecycleLock) {
            if (!detached.compareAndSet(false, true)) {
                return
            }
            activeIsolateSession = null
            val drained = retainedTokens.values.filter { it > 0 }
            retainedTokens.clear()
            val waiters = ArrayList(pendingReadyResults)
            pendingReadyResults.clear()
            activeRetirements += drained.size
            Pair(drained, waiters)
        }
        if (abandonedWaiters.isNotEmpty()) {
            mainHandler.post {
                for (waiter in abandonedWaiters) {
                    waiter.success(false)
                }
            }
        }
        if (activeTokens.isEmpty()) {
            Log.i(TAG, "retire skipped reason=detach detail=not-held")
        } else {
            for (token in activeTokens) {
                submitTrackedRetire(token, "detach", null)
            }
        }
        awaitActiveRetirements(12_000L)
    }

    private fun awaitActiveRetirements(timeoutMillis: Long) {
        val deadlineNanos = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMillis)
        synchronized(lifecycleLock) {
            while (activeRetirements > 0) {
                val remainingMillis = TimeUnit.NANOSECONDS.toMillis(deadlineNanos - System.nanoTime())
                if (remainingMillis <= 0L) {
                    Log.w(TAG, "detach timed out waiting for $activeRetirements active retirements")
                    break
                }
                try {
                    lifecycleLock.wait(remainingMillis)
                } catch (_: InterruptedException) {
                    Thread.currentThread().interrupt()
                    break
                }
            }
        }
    }

    private fun submitTrackedRetire(token: Long, reason: String, onTokenDone: (() -> Unit)?) {
        try {
            retireExecutor.execute {
                try {
                    retireToken(token, reason)
                } finally {
                    onTokenDone?.invoke()
                    finishTrackedRetire()
                }
            }
        } catch (error: Throwable) {
            try {
                retireToken(token, reason)
            } finally {
                onTokenDone?.invoke()
                finishTrackedRetire()
            }
            Log.e(TAG, "retire dispatch fallback ${error.javaClass.simpleName}", error)
        }
    }

    private fun finishTrackedRetire() {
        val waiters: List<Result> = synchronized(lifecycleLock) {
            if (activeRetirements > 0) {
                activeRetirements -= 1
            }
            if (activeRetirements == 0) {
                lifecycleLock.notifyAll()
                val drained = ArrayList(pendingReadyResults)
                pendingReadyResults.clear()
                drained
            } else {
                emptyList()
            }
        }
        if (waiters.isNotEmpty()) {
            mainHandler.post {
                val ready = platformUsable && !detached.get()
                for (waiter in waiters) {
                    waiter.success(ready)
                }
            }
        }
    }

    override fun onMethodCall(call: MethodCall, result: Result) {
        when (call.method) {
            "ensureReady" -> {
                val isolateSession = call.argument<String>("isolateSession")
                var replyNow: Boolean? = null
                var staleTokens: List<Long> = emptyList()
                synchronized(lifecycleLock) {
                    if (detached.get()) {
                        replyNow = false
                    } else {
                        if (!isolateSession.isNullOrEmpty()) {
                            val previous = activeIsolateSession
                            activeIsolateSession = isolateSession
                            if (previous != null && previous != isolateSession) {
                                staleTokens = retainedTokens.values.filter { it > 0 }
                                retainedTokens.clear()
                            }
                        }
                        if (staleTokens.isNotEmpty()) {
                            activeRetirements += staleTokens.size
                            pendingReadyResults.add(result)
                        } else if (activeRetirements > 0) {
                            // Also wait for any explicit `retire()` or replacement still draining so a
                            // restarted isolate never races the Android process lease.
                            pendingReadyResults.add(result)
                        } else {
                            replyNow = platformUsable
                        }
                    }
                }
                if (replyNow != null) {
                    result.success(replyNow)
                } else if (staleTokens.isNotEmpty()) {
                    // Hot Restart replaced the Dart isolate over the same FlutterEngine: retire
                    // every token concurrently before returning.
                    for (token in staleTokens) {
                        submitTrackedRetire(token, "hot-restart", null)
                    }
                }
            }
            "hold" -> {
                val ownerId = call.argument<String>("ownerId") ?: ""
                val isolateSession = call.argument<String>("isolateSession")
                result.success(hold(ownerId, isolateSession))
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

    private fun hold(ownerId: String, isolateSession: String? = null): Boolean {
        if (!platformUsable) {
            Log.w(TAG, "hold skipped reason=unavailable")
            return false
        }
        val raw = parseOwnerId(ownerId)
        if (raw == null) {
            Log.w(TAG, "hold rejected reason=invalid-owner-id ownerId=$ownerId")
            return false
        }
        var supersededToken: Long? = null
        var rejectedToken: Long? = null
        var rejectedReason: String? = null
        val heldToken: Long = synchronized(lifecycleLock) {
            val isDetached = detached.get()
            val staleSession =
                !isolateSession.isNullOrEmpty() &&
                    activeIsolateSession != null &&
                    activeIsolateSession != isolateSession
            if (isDetached || staleSession) {
                // Retain and immediately schedule off-thread retirement so a Hot Restart race
                // where an old isolate's `hold` arrives after `ensureReady(newSession)` or detach
                // cannot strand a live native process lease.
                val lateToken = try {
                    CentralLifetime.hold(raw)
                } catch (error: Throwable) {
                    Log.e(TAG, "hold late-retire failed ownerId=$ownerId ${error.javaClass.simpleName}", error)
                    -1L
                }
                if (lateToken > 0) {
                    rejectedToken = lateToken
                    rejectedReason = if (isDetached) "detach-late" else "stale-isolate"
                    activeRetirements += 1
                }
                Log.w(
                    TAG,
                    "hold skipped reason=${if (isDetached) "detach" else "stale-isolate"} ownerId=$ownerId",
                )
                -1L
            } else {
                // Non-blocking O(1) Rust map lookup + Arc clone; never block the UI main thread on
                // `retireToken(...)` in any rejection or supersede path.
                val token = try {
                    CentralLifetime.hold(raw)
                } catch (error: Throwable) {
                    Log.e(TAG, "hold failed ownerId=$ownerId ${error.javaClass.simpleName}", error)
                    -1L
                }
                if (token <= 0) {
                    Log.w(TAG, "hold failed ownerId=$ownerId code=$token")
                    -1L
                } else {
                    if (!isolateSession.isNullOrEmpty() && activeIsolateSession == null) {
                        activeIsolateSession = isolateSession
                    }
                    val prev = retainedTokens.put(raw, token)
                    if (prev != null && prev > 0 && prev != token) {
                        supersededToken = prev
                        activeRetirements += 1
                    }
                    token
                }
            }
        }
        rejectedToken?.let { token ->
            submitTrackedRetire(token, rejectedReason ?: "stale-isolate", null)
        }
        if (heldToken <= 0) {
            return false
        }
        supersededToken?.let { prev ->
            submitTrackedRetire(prev, "replaced", null)
        }
        Log.i(TAG, "hold ownerId=$ownerId token=$heldToken")
        return true
    }

    private fun retire(ownerId: String, onComplete: () -> Unit) {
        val activeTokens: List<Long> = synchronized(lifecycleLock) {
            val drained: List<Long> = if (ownerId.isEmpty()) {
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
            val positive = drained.filter { it > 0 }
            activeRetirements += positive.size
            positive
        }
        if (activeTokens.isEmpty()) {
            Log.i(TAG, "retire skipped reason=dart detail=not-held")
            onComplete()
            return
        }
        // Run every token concurrently off the main thread while tracking each in the unified
        // `activeRetirements` barrier, resolving the Dart Future once this call's tokens finish.
        val remaining = AtomicInteger(activeTokens.size)
        for (token in activeTokens) {
            submitTrackedRetire(token, "dart") {
                if (remaining.decrementAndGet() == 0) {
                    onComplete()
                }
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
