package my.rfhn.app.terralink.core

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Locale
import java.util.TimeZone

class DatesTest {
    private val locale = Locale.getDefault()
    private val zone = TimeZone.getDefault()

    @After
    fun restore() {
        Locale.setDefault(locale)
        TimeZone.setDefault(zone)
    }

    @Test
    fun theDateLooksTheSameInEveryLanguage() {
        TimeZone.setDefault(TimeZone.getTimeZone("Asia/Kuala_Lumpur"))
        val at = 1_786_118_645_000 // 8 August 2026, 00:04:05 in Kuala Lumpur
        for (tag in listOf("en-US", "en-GB", "ms-MY", "ar-EG", "th-TH-u-ca-buddhist", "ja-JP")) {
            Locale.setDefault(Locale.forLanguageTag(tag))
            assertEquals(tag, "08/08/2026", Dates.day(at))
            assertTrue(tag, Dates.dateTime(at).startsWith("08/08/2026, "))
        }
        Locale.setDefault(Locale.UK)
        assertEquals("08/08/2026, 00:04:05", Dates.dateTime(at, seconds = true))
    }
}
