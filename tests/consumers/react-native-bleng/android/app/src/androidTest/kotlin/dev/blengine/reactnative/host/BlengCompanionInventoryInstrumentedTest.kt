package dev.blengine.reactnative.host

import androidx.test.platform.app.InstrumentationRegistry
import dev.blengine.reactnative.bleng.AndroidRustCentralOwner
import dev.bleng_core.DeviceQueryKind
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Companion inventory through the real Android backend, without BLeng, the RN runtime or RF work.
 *
 * `start()` only reads the adapter snapshot: no radio command, no scan and no connection. The
 * companion query then calls `CompanionDeviceManager` through the production backend, which is the
 * part a fake backend cannot reach. An empty list is a valid answer: this asserts the engine
 * contract and that a system association is never reported as a link.
 */
class BlengCompanionInventoryInstrumentedTest {
    @Test
    fun companionInventoryIsReadThroughTheRealBackend() = runBlocking {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        AndroidRustCentralOwner.initializePlatform(context)
        val owner = AndroidRustCentralOwner()
        try {
            withTimeout(START_TIMEOUT_MS) { owner.start() }
        } catch (error: Throwable) {
            closeQuietly(owner)
            throw error
        }
        try {
            val query = owner.beginQueryDevices(
                DeviceQueryKind.COMPANION,
                emptyList(),
            )
            val devices = withTimeout(READ_TIMEOUT_MS) { query.wait(10_000u) }
            devices.forEach { record ->
                assertTrue("an inventory record always carries a key", record.key.isNotEmpty())
                assertFalse(
                    "a companion association is not a live link",
                    record.connected,
                )
                assertFalse(
                    "a companion association is not a bond report",
                    record.bonded,
                )
            }
        } finally {
            withTimeout(START_TIMEOUT_MS) { owner.closeResult() }
        }
    }

    private suspend fun closeQuietly(owner: AndroidRustCentralOwner) {
        runCatching { withTimeout(START_TIMEOUT_MS) { owner.closeResult() } }
    }

    private companion object {
        const val START_TIMEOUT_MS = 60_000L
        const val READ_TIMEOUT_MS = 60_000L
    }
}
