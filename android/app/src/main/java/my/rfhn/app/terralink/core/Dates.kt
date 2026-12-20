package my.rfhn.app.terralink.core

import java.text.DateFormat
import java.text.SimpleDateFormat
import java.time.LocalDate
import java.time.format.DateTimeFormatter
import java.util.Date
import java.util.Locale

/** Dates as TerraLink shows them: DD/MM/YYYY in any language, with the time as this phone shows it. */
object Dates {
    fun day(epochMs: Long): String = SimpleDateFormat("dd/MM/yyyy", Locale.ROOT).format(Date(epochMs))

    /** The label above a day's messages: "Today", "Yesterday" or "29 December 2026", in English like the rest of the app. */
    fun dayLabel(day: LocalDate, today: LocalDate): String = when (day) {
        today -> "Today"
        today.minusDays(1) -> "Yesterday"
        else -> day.format(DateTimeFormatter.ofPattern("d MMMM yyyy", Locale.ENGLISH))
    }

    /** "20/12/2026, 21:05" or "20/12/2026, 9:05 PM". */
    fun dateTime(epochMs: Long, seconds: Boolean = false): String {
        val time = DateFormat.getTimeInstance(if (seconds) DateFormat.MEDIUM else DateFormat.SHORT)
        return "${day(epochMs)}, ${time.format(Date(epochMs))}"
    }
}
