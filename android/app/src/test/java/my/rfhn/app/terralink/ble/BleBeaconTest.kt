package my.rfhn.app.terralink.ble

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class BleBeaconTest {
    private fun bytes(vararg b: Int) = ByteArray(b.size) { b[it].toByte() }

    /** The same bytes as in the PC's own test (windows/src-tauri/src/ble.rs). */
    private val pc = bytes(1, 0, 0, 0, 0, 0, 0, 0xa3, 0xf9, 0xc2, 0xe1, 0, 0, 1)

    @Test
    fun aPcWithoutANetworkTakesLinks() {
        val ad = BleBeacon.decode(pc)!!
        assertTrue(ad.pcLinks)
        assertNull(ad.ip)
        assertEquals(0, ad.psm)
        assertEquals("a3f9c2e1", ad.prefix.joinToString("") { "%02x".format(it) })
        // Without the last byte there is nothing to connect to.
        assertNull(BleBeacon.decode(pc.copyOf(13)))
    }

    @Test
    fun phonesAndMacsAreNotTakenForPcs() {
        val ad = BleBeacon.decode(bytes(1, 10, 0, 0, 7, 0xaf, 0xc9, 0xa3, 0xf9, 0xc2, 0xe1, 0, 0x81))!!
        assertFalse(ad.pcLinks)
        assertEquals("10.0.0.7", ad.ip)
        assertEquals(45001, ad.port)
        assertEquals(0x81, ad.psm)
    }
}
