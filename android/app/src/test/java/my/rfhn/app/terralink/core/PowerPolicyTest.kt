package my.rfhn.app.terralink.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PowerPolicyTest {
    @Test
    fun batteryTurnsLowBelow15AndRecoversAt20() {
        assertFalse(PowerPolicy.lowBattery(wasLow = false, percent = 15, charging = false))
        assertTrue(PowerPolicy.lowBattery(wasLow = false, percent = 14, charging = false))
        assertTrue(PowerPolicy.lowBattery(wasLow = true, percent = 19, charging = false))
        assertFalse(PowerPolicy.lowBattery(wasLow = false, percent = 19, charging = false))
        assertFalse(PowerPolicy.lowBattery(wasLow = true, percent = 20, charging = false))
    }

    @Test
    fun chargingOrAnUnknownLevelIsNeverLow() {
        assertFalse(PowerPolicy.lowBattery(wasLow = true, percent = 3, charging = true))
        assertFalse(PowerPolicy.lowBattery(wasLow = true, percent = 255, charging = false))
    }

    @Test
    fun lowBatteryTurnsEmergencyIntoEco() {
        assertEquals(BeaconMode.EMERGENCY, PowerPolicy.effectiveMode(BeaconMode.EMERGENCY, lowBattery = false))
        assertEquals(BeaconMode.ECO, PowerPolicy.effectiveMode(BeaconMode.EMERGENCY, lowBattery = true))
        assertEquals(BeaconMode.ECO, PowerPolicy.effectiveMode(BeaconMode.ECO, lowBattery = false))
    }

    @Test
    fun emergencyAndCallsStayAwake() {
        assertTrue(PowerPolicy.keepAwake(BeaconMode.EMERGENCY, inCall = false))
        assertTrue(PowerPolicy.keepAwake(BeaconMode.ECO, inCall = true))
        assertTrue(PowerPolicy.keepAwake(BeaconMode.ECO, inCall = false, sos = true))
        assertFalse(PowerPolicy.keepAwake(BeaconMode.ECO, inCall = false))
    }

    @Test
    fun nothingStartsTheRadioAfterTheUserStoppedIt() {
        StartCause.entries.forEach {
            assertFalse(it.name, PowerPolicy.mayStart(it, wanted = false, hasIdentity = true, startAfterReboot = true))
            assertFalse(it.name, PowerPolicy.mayStart(it, wanted = true, hasIdentity = false, startAfterReboot = true))
            assertTrue(it.name, PowerPolicy.mayStart(it, wanted = true, hasIdentity = true, startAfterReboot = true))
        }
    }

    @Test
    fun theRebootSettingOnlyAffectsReboots() {
        StartCause.entries.forEach {
            val may = PowerPolicy.mayStart(it, wanted = true, hasIdentity = true, startAfterReboot = false)
            assertEquals(it.name, it != StartCause.REBOOT, may)
        }
    }

    @Test
    fun phoneMakersAreRecognisedByManufacturerOrBrand() {
        assertEquals(OemBrand.OPPO, OemBrand.of("realme", "realme"))
        assertEquals(OemBrand.XIAOMI, OemBrand.of("Xiaomi", "POCO"))
        assertEquals(OemBrand.SAMSUNG, OemBrand.of("samsung", "samsung"))
        assertEquals(OemBrand.HUAWEI, OemBrand.of("HONOR", "HONOR"))
        assertNull(OemBrand.of("Google", "google"))
    }
}
