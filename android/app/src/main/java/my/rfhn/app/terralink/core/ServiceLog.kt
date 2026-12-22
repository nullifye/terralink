package my.rfhn.app.terralink.core

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Build
import android.os.SystemClock
import android.util.Log
import androidx.annotation.RequiresApi
import java.io.File

/**
 * What happened to the background service: starts, swipes from Recents, stops, blocked starts and
 * mode changes. Kept in a private file on this phone; no peers, messages or locations.
 */
object ServiceLog {
    private const val TAG = "TerraLink"
    private const val KEEP = 200

    class Entry(val at: Long, val elapsed: Long, val uptime: Long, val text: String)

    private lateinit var file: File
    private var lines = 0

    /** Clock readings when the service started: (elapsed, uptime). Null while it is stopped. */
    @Volatile private var started: Pair<Long, Long>? = null

    fun init(ctx: Context) {
        file = File(ctx.filesDir, "service_log.txt")
        lines = runCatching { file.readLines().size }.getOrDefault(0)
    }

    @Synchronized
    fun add(text: String) {
        Log.i(TAG, "service: $text")
        if (!::file.isInitialized) return
        runCatching {
            if (lines >= KEEP * 2) {
                val kept = file.readLines().takeLast(KEEP)
                file.writeText(kept.joinToString("\n", postfix = "\n"))
                lines = kept.size
            }
            val clean = text.replace('\n', ' ').replace('|', '/')
            file.appendText("${System.currentTimeMillis()}|${SystemClock.elapsedRealtime()}|${SystemClock.uptimeMillis()}|$clean\n")
            lines++
        }.onFailure { Log.w(TAG, "service log not written", it) }
    }

    fun serviceStarted() {
        started = SystemClock.elapsedRealtime() to SystemClock.uptimeMillis()
    }

    fun serviceStopped() {
        started = null
    }

    /** How long the service has run, and how much of that the processor slept (ms). Null when stopped. */
    fun running(): Pair<Long, Long>? = started?.let { (elapsed, uptime) ->
        val ran = SystemClock.elapsedRealtime() - elapsed
        ran to (ran - (SystemClock.uptimeMillis() - uptime)).coerceAtLeast(0)
    }

    /** Newest first. */
    @Synchronized
    fun entries(max: Int): List<Entry> = runCatching {
        file.readLines().takeLast(max).mapNotNull(::parse).reversed()
    }.getOrDefault(emptyList())

    private fun parse(line: String): Entry? {
        val p = line.split('|', limit = 4)
        if (p.size < 4) return null
        return Entry(p[0].toLongOrNull() ?: return null, p[1].toLongOrNull() ?: 0, p[2].toLongOrNull() ?: 0, p[3])
    }

    /** Why Android says the app's process ended, newest first (Android 11+): (when, reason). */
    fun exits(ctx: Context, max: Int): List<Pair<Long, String>> {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return emptyList()
        val am = ctx.getSystemService(ActivityManager::class.java)
        return runCatching {
            am.getHistoricalProcessExitReasons(ctx.packageName, 0, max).map { it.timestamp to reason(it) }
        }.getOrDefault(emptyList())
    }

    /**
     * When the phone's own system last force-stopped TerraLink (Honor's iAware, for example), if
     * that is how the process last ended (Android 11+). Not after an update or a stop by the user.
     */
    fun lastSystemStop(ctx: Context): Long? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return null
        val am = ctx.getSystemService(ActivityManager::class.java)
        val last = runCatching { am.getHistoricalProcessExitReasons(ctx.packageName, 0, 1).firstOrNull() }.getOrNull() ?: return null
        return last.timestamp.takeIf { isSystemStop(last.reason, last.description) }
    }

    /**
     * A force stop that system_server asked for itself: "stop my.rfhn.app.terralink due to from
     * pid 2008 (system) iAware…". A stop from the Settings app names that app instead, and an
     * update names installPackageLI.
     */
    internal fun isSystemStop(reason: Int, description: String?): Boolean {
        val d = description.orEmpty()
        return reason == ApplicationExitInfo.REASON_USER_REQUESTED && "(system)" in d && "installPackage" !in d
    }

    @RequiresApi(Build.VERSION_CODES.R)
    private fun reason(e: ApplicationExitInfo): String {
        val label = when (e.reason) {
            ApplicationExitInfo.REASON_ANR -> "not responding"
            ApplicationExitInfo.REASON_CRASH, ApplicationExitInfo.REASON_CRASH_NATIVE -> "crash"
            ApplicationExitInfo.REASON_EXIT_SELF -> "closed itself"
            ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE -> "stopped for using too many resources"
            ApplicationExitInfo.REASON_LOW_MEMORY -> "low memory"
            ApplicationExitInfo.REASON_PERMISSION_CHANGE -> "permission changed"
            ApplicationExitInfo.REASON_SIGNALED -> "killed by signal ${e.status}"
            ApplicationExitInfo.REASON_USER_REQUESTED -> "stopped by the user or an update"
            ApplicationExitInfo.REASON_PACKAGE_UPDATED -> "app updated"
            ApplicationExitInfo.REASON_USER_STOPPED -> "phone user stopped"
            else -> "other (${e.reason})"
        }
        // Whole, so a maker's own reason (such as Honor's "iAware…") can be read.
        val detail = e.description?.replace('\n', ' ')?.take(400).orEmpty()
        return if (detail.isEmpty()) label else "$label: $detail"
    }

    fun time(epochMs: Long): String = Dates.dateTime(epochMs, seconds = true)

    /** "2 h 5 min", "3 min", "12 s". */
    fun span(ms: Long): String {
        val s = ms / 1000
        return when {
            s < 60 -> "$s s"
            s < 3600 -> "${s / 60} min"
            else -> "${s / 3600} h ${s % 3600 / 60} min"
        }
    }

    /** "3 h 2 min, processor asleep 41%", or "Not running". */
    fun runningText(): String {
        val (ran, slept) = running() ?: return "Not running"
        return "${span(ran)}, processor asleep ${if (ran > 0) slept * 100 / ran else 0}%"
    }

    /** Plain text for the shared diagnostics report. */
    fun report(ctx: Context): String = buildString {
        appendLine("Background")
        appendLine("  running: ${runningText()}")
        appendLine("  battery optimisation: ${if (BackgroundHealth.unrestricted.value) "off for TerraLink" else "on"}")
        appendLine("  mode: ${NodeRepository.effectiveMode.value.label}${if (NodeRepository.lowBattery.value) " (low battery)" else ""}")
        val exits = exits(ctx, 5)
        if (exits.isNotEmpty()) {
            appendLine("  last exits:")
            exits.forEach { (at, why) -> appendLine("    ${time(at)}  $why") }
        }
        appendLine("  events:")
        val events = entries(40)
        events.forEachIndexed { i, e ->
            appendLine("    ${time(e.at)}  ${e.text}${events.getOrNull(i + 1)?.let { sleptSince(it, e) }.orEmpty()}")
        }
    }

    /** " [processor asleep 61% of the 7 h 2 min before]"; empty across a reboot, when the clocks restart. */
    private fun sleptSince(from: Entry, to: Entry): String {
        val ran = to.elapsed - from.elapsed
        if (ran < 60_000 || to.uptime < from.uptime) return ""
        val slept = (ran - (to.uptime - from.uptime)).coerceAtLeast(0)
        return " [processor asleep ${slept * 100 / ran}% of the ${span(ran)} before]"
    }
}
