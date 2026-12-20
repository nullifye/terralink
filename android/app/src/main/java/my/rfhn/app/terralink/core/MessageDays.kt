package my.rfhn.app.terralink.core

import uniffi.terralink_core.ChatMessage
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId

/** Messages sent on one day, under one label. [first] is the place of the first of them in the whole list. */
internal class MessageDay(val date: LocalDate, val key: Long, val first: Int, val messages: List<ChatMessage>)

/**
 * [list] split where the day changes, in its own order. A message held up for a moment around
 * midnight can bring a day back, so keys count how often a day has come.
 */
internal fun daysOf(list: List<ChatMessage>, zone: ZoneId): List<MessageDay> {
    val days = ArrayList<MessageDay>()
    val seen = HashMap<LocalDate, Int>()
    var at = 0
    while (at < list.size) {
        val date = Instant.ofEpochSecond(list[at].timestampEpoch.toLong()).atZone(zone).toLocalDate()
        val from = date.atStartOfDay(zone).toEpochSecond().toULong()
        val to = date.plusDays(1).atStartOfDay(zone).toEpochSecond().toULong()
        var end = at + 1
        while (end < list.size && list[end].timestampEpoch in from..<to) end++
        val times = seen.merge(date, 1, Int::plus)!!
        days += MessageDay(date, date.toEpochDay() * 1000 + times, at, list.subList(at, end))
        at = end
    }
    return days
}

/** Where message [index] is in a list that shows a label above each day. */
internal fun List<MessageDay>.position(index: Int): Int = index + count { it.first <= index }
