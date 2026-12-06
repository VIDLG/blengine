package dev.blengine.reactnative.host

import android.content.ComponentName
import android.os.SystemClock
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.StaleObjectException
import androidx.test.uiautomator.Until
import com.facebook.react.ReactApplication
import org.junit.Assert.assertNotNull
import org.junit.Assert.fail
import org.junit.Test

/**
 * Engine reload is a lifecycle fact, not a UI gesture: the ubrn bridge must retire the Rust owner
 * when React Native tears the JS runtime down, or the successor session is refused by the Android
 * backend's "one owner per process" guard.
 *
 * The test starts a session through the App's own UI, reloads the React host, waits for the fresh
 * JS runtime to reach its idle state, and starts a second session. A missing retirement shows up
 * as `state=failed` on the second start (the backend reports the seam as busy); a passing run shows
 * `state=started` twice. It deliberately does not scan: no fixture, no radio claim, no permission
 * grant.
 */
class BlengEngineReloadInstrumentedTest {
    @Test
    fun reloadRetiresTheOldOwnerAndAFreshSessionStarts() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val device = UiDevice.getInstance(instrumentation)
        val activity = ComponentName(context, MainActivity::class.java).flattenToString()

        device.executeShellCommand("am start -W -n $activity")
        awaitStatus(device, "state=idle", IDLE_TIMEOUT_MS)
        tapStartSession(device)
        awaitStatus(device, "state=started", START_TIMEOUT_MS)

        val host = (context.applicationContext as ReactApplication).reactHost
        assertNotNull("the App must expose a ReactHost for the reload gate", host)
        host!!.reload("bleng-ubrn-engine-reload")

        // The old runtime's teardown is what retires the owner; the new runtime is a fresh JS
        // global scope and must reach idle before a session can be assembled again.
        awaitStatus(device, "state=idle", RELOAD_TIMEOUT_MS)
        tapStartSession(device)
        awaitStatus(device, "state=started", START_TIMEOUT_MS)
    }

    private fun tapStartSession(device: UiDevice) {
        val deadline = SystemClock.uptimeMillis() + CONTROL_TIMEOUT_MS
        while (SystemClock.uptimeMillis() < deadline) {
            val button = device.findObject(By.desc("START SESSION"))
            if (button != null) {
                try {
                    button.click()
                    return
                } catch (_: StaleObjectException) {
                    // The App re-rendered between lookup and click; look again.
                }
            }
            SystemClock.sleep(POLL_MS)
        }
        error("START SESSION was not clickable")
    }

    /** Returns the status text once it contains [needle]; fails with the last text otherwise. */
    private fun awaitStatus(device: UiDevice, needle: String, timeoutMs: Long): String {
        val deadline = SystemClock.uptimeMillis() + timeoutMs
        var last: String? = null
        while (SystemClock.uptimeMillis() < deadline) {
            val text = try {
                device.findObject(By.res("run-status"))?.text
            } catch (_: StaleObjectException) {
                null
            }
            if (text != null) {
                if (text.contains(needle)) {
                    return text
                }
                last = text
            }
            SystemClock.sleep(POLL_MS)
        }
        fail("run-status never showed `$needle`; last: ${last ?: "<absent>"}")
        error("unreachable")
    }

    private companion object {
        const val POLL_MS = 200L
        const val CONTROL_TIMEOUT_MS = 20_000L
        const val IDLE_TIMEOUT_MS = 30_000L
        const val START_TIMEOUT_MS = 30_000L
        const val RELOAD_TIMEOUT_MS = 60_000L
    }
}
