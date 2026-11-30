package dev.blehub.android

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

/**
 * The ATT code is the only field that names what the *peer* answered, so it must not be inferred
 * from any status: a remote ATT error is `0x01-0x11`, while stack-level `GATT_*` codes (133, 257,
 * …) describe this phone's own stack and are not ATT responses.
 */
class AndroidBackendErrorsTest {
    @Test
    fun aRemoteAttStatusIsNamedAsAnAttCode() {
        val details = gattError("Android characteristic write ended with status 14", 0x0E).platformDetails
            ?: error("a GATT failure carries platform details")
        assertEquals(0x0E, details.status)
        assertEquals(0x0E, details.attCode)
        assertEquals("14", details.code)
    }

    @Test
    fun aStackLevelGattStatusIsNotAnAttCode() {
        val details = gattError("Android characteristic write ended with status 133", 133).platformDetails
            ?: error("a GATT failure carries platform details")
        assertEquals(133, details.status)
        assertNull(details.attCode)
    }

    @Test
    fun aLocalRefusalHasNeitherStatusNorAttCode() {
        val details = gattError("Android rejected the characteristic write request").platformDetails
            ?: error("a GATT failure carries platform details")
        assertNull(details.status)
        assertNull(details.attCode)
    }
}
