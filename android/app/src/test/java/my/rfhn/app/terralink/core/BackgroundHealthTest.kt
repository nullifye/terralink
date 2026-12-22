package my.rfhn.app.terralink.core

import android.app.ApplicationExitInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class BackgroundHealthTest {
    @Test
    fun honorsSystemStopIsNoticed() {
        // As an Honor 90 Lite reported it.
        val honor = "[FORCE STOP] stop my.rfhn.app.terralink due to from pid 2008 (system) iAwareR[Th"
        assertTrue(ServiceLog.isSystemStop(ApplicationExitInfo.REASON_USER_REQUESTED, honor))
    }

    @Test
    fun updatesAndStopsByThePhonesUserAreNot() {
        val update = "stop my.rfhn.app.terralink due to installPackageLI"
        assertFalse(ServiceLog.isSystemStop(ApplicationExitInfo.REASON_USER_REQUESTED, update))
        assertFalse(ServiceLog.isSystemStop(ApplicationExitInfo.REASON_PACKAGE_UPDATED, update))
        val settings = "[FORCE STOP] stop my.rfhn.app.terralink due to from pid 9120 (com.android.settings)"
        assertFalse(ServiceLog.isSystemStop(ApplicationExitInfo.REASON_USER_REQUESTED, settings))
        assertFalse(ServiceLog.isSystemStop(ApplicationExitInfo.REASON_USER_REQUESTED, null))
        assertFalse(ServiceLog.isSystemStop(ApplicationExitInfo.REASON_LOW_MEMORY, "from pid 2008 (system)"))
    }

    @Test
    fun honorPhonesGetTheHuaweiAndHonorSteps() {
        assertEquals(OemBrand.HUAWEI, OemBrand.of("HONOR", "HONOR"))
        assertTrue(OemBrand.HUAWEI.steps.any { "Recents" in it })
    }
}
