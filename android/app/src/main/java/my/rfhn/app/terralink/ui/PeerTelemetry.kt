package my.rfhn.app.terralink.ui

import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Battery0Bar
import androidx.compose.material.icons.filled.Battery1Bar
import androidx.compose.material.icons.filled.Battery2Bar
import androidx.compose.material.icons.filled.Battery3Bar
import androidx.compose.material.icons.filled.Battery4Bar
import androidx.compose.material.icons.filled.Battery5Bar
import androidx.compose.material.icons.filled.Battery6Bar
import androidx.compose.material.icons.filled.BatteryChargingFull
import androidx.compose.material.icons.filled.BatteryFull
import androidx.compose.material.icons.filled.DoNotDisturbOn
import androidx.compose.material.icons.filled.Vibration
import androidx.compose.material.icons.automirrored.filled.VolumeOff
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.terralink_core.BatteryLevel
import uniffi.terralink_core.PeerInfo
import uniffi.terralink_core.RouteKind
import uniffi.terralink_core.SoundMode
import uniffi.terralink_core.batteryLevel
import uniffi.terralink_core.soundIsQuiet
import uniffi.terralink_core.soundLabel
import java.text.DateFormat
import java.util.Date

/**
 * Platform bits of peer telemetry. The rules and labels themselves (route kind, can call,
 * distance, battery, sound …) come from the core in `PeerInfo.status`, shared with the Mac.
 */
object PeerTelemetry {
    /** Colour of a route: Wi-Fi green, Bluetooth indigo, LoRa amber, mesh relay orange. */
    @Composable
    fun routeColor(route: RouteKind): Color = when (route) {
        RouteKind.WIFI -> tl.green
        RouteKind.BLUETOOTH -> tl.indigo
        RouteKind.LORA, RouteKind.MESH_LORA -> tl.amber
        RouteKind.MESH -> tl.orange
    }

    @Composable
    fun batteryColor(level: BatteryLevel, normal: Color = tl.secondary): Color = when (level) {
        BatteryLevel.CHARGING -> tl.green
        BatteryLevel.CRITICAL -> tl.red
        BatteryLevel.LOW -> tl.orange
        BatteryLevel.NORMAL -> normal
        BatteryLevel.UNKNOWN -> tl.secondary
    }

    /** "Just now", "5 min ago" … from the core; older than a day, the date in this phone's format. */
    fun relativeTime(epochSecs: ULong, nowMillis: Long = System.currentTimeMillis()): String =
        uniffi.terralink_core.relativeTime(epochSecs, (nowMillis / 1000).toULong()) ?: dateTime(epochSecs)

    fun dateTime(epochSecs: ULong): String =
        DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT).format(Date(epochSecs.toLong() * 1000))
}

/** Shown only when the peer probably won't hear an alert (vibrate, silent, DND, volume 0). */
@Composable
fun SoundIndicator(p: PeerInfo) = SoundIndicator(p.soundMode, p.volumePercent)

/**
 * The alert mode as an icon: orange when an alert probably won't be heard. With [showRinging],
 * a ringer that is on shows too (for known devices, where every last known state matters).
 */
@Composable
fun SoundIndicator(mode: SoundMode, volume: UByte, showRinging: Boolean = false) {
    val quiet = soundIsQuiet(mode, volume)
    if (!quiet && !(showRinging && mode == SoundMode.SOUND)) return
    val icon = when (mode) {
        SoundMode.VIBRATE -> Icons.Filled.Vibration
        SoundMode.DO_NOT_DISTURB -> Icons.Filled.DoNotDisturbOn
        SoundMode.SOUND -> if (quiet) Icons.AutoMirrored.Filled.VolumeOff else Icons.AutoMirrored.Filled.VolumeUp
        else -> Icons.AutoMirrored.Filled.VolumeOff
    }
    Icon(icon, soundLabel(mode, volume), tint = if (quiet) tl.orange else tl.secondary, modifier = Modifier.size(14.dp))
}

/** Battery glyph + percentage; hidden when the peer does not report a battery. */
@Composable
fun BatteryIndicator(p: PeerInfo, showText: Boolean = true) =
    BatteryIndicator(p.batteryPercent, p.batteryCharging, showText)

@Composable
fun BatteryIndicator(percent: UByte, charging: Boolean, showText: Boolean = true) {
    val pct = percent.toInt()
    if (pct > 100) return
    val color = PeerTelemetry.batteryColor(batteryLevel(percent, charging))
    val icon = when {
        charging -> Icons.Filled.BatteryChargingFull
        pct >= 95 -> Icons.Filled.BatteryFull
        pct >= 80 -> Icons.Filled.Battery6Bar
        pct >= 65 -> Icons.Filled.Battery5Bar
        pct >= 50 -> Icons.Filled.Battery4Bar
        pct >= 35 -> Icons.Filled.Battery3Bar
        pct >= 20 -> Icons.Filled.Battery2Bar
        pct >= 8 -> Icons.Filled.Battery1Bar
        else -> Icons.Filled.Battery0Bar
    }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Icon(icon, "Battery $pct%", tint = color, modifier = Modifier.size(14.dp))
        if (showText) {
            Spacer(Modifier.width(1.dp))
            Text("$pct%", color = color, fontSize = 11.sp)
        }
    }
}
