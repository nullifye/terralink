package my.rfhn.app.terralink.core

import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.terralink_core.ChatMessage
import uniffi.terralink_core.DeliveryStatus
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.ZoneId
import java.util.Locale

class MessageDaysTest {
    private val zone = ZoneId.of("Asia/Kuala_Lumpur")

    private fun at(day: Int, hour: Int, minute: Int): ChatMessage {
        val epoch = LocalDateTime.of(2026, 12, day, hour, minute).atZone(zone).toEpochSecond()
        return ChatMessage(
            messageId = "$day-$hour-$minute", senderId = "a", senderName = "A", recipientId = null, text = "", timestampEpoch = epoch.toULong(),
            hops = 1u, isOutgoing = false, status = DeliveryStatus.DELIVERED, call = null, isRequest = false, groupId = null, voice = null, receipts = null,
        )
    }

    @Test
    fun aLabelStandsAboveEachDay() {
        val list = listOf(at(17, 9, 0), at(19, 0, 0), at(19, 23, 59), at(20, 0, 0))
        val days = daysOf(list, zone)
        assertEquals(listOf(17, 19, 20), days.map { it.date.dayOfMonth })
        assertEquals(listOf(1, 2, 1), days.map { it.messages.size })
        // label, 17, label, 19, 19, label, 20
        assertEquals(listOf(1, 3, 4, 6), list.indices.map(days::position))
    }

    @Test
    fun aMessageHeldUpAroundMidnightKeepsItsPlaceAndDay() {
        val days = daysOf(listOf(at(19, 23, 59), at(20, 0, 1), at(19, 23, 59), at(20, 0, 2)), zone)
        assertEquals(listOf(19, 20, 19, 20), days.map { it.date.dayOfMonth })
        assertEquals(4, days.map { it.key }.toSet().size)
    }

    @Test
    fun theDayIsThatOfThePhonesTimeZone() {
        val late = listOf(at(20, 1, 0))
        assertEquals(LocalDate.of(2026, 12, 20), daysOf(late, zone).single().date)
        assertEquals(LocalDate.of(2026, 12, 19), daysOf(late, ZoneId.of("UTC")).single().date)
        assertEquals(emptyList<MessageDay>(), daysOf(emptyList(), zone))
    }

    @Test
    fun labelsReadTodayYesterdayOrTheDate() {
        val today = LocalDate.of(2027, 1, 1)
        val before = Locale.getDefault()
        try {
            for (tag in listOf("en-US", "ms-MY", "ar-EG")) {
                Locale.setDefault(Locale.forLanguageTag(tag))
                assertEquals("Today", Dates.dayLabel(today, today))
                assertEquals("Yesterday", Dates.dayLabel(LocalDate.of(2026, 12, 31), today))
                assertEquals("29 December 2026", Dates.dayLabel(LocalDate.of(2026, 12, 29), today))
                // A device whose clock runs ahead.
                assertEquals("2 January 2027", Dates.dayLabel(LocalDate.of(2027, 1, 2), today))
            }
        } finally {
            Locale.setDefault(before)
        }
    }
}
