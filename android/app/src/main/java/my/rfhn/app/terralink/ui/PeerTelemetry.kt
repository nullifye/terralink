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
import uniffi.terralink_core.LinkKind
import uniffi.terralink_core.PeerInfo
import uniffi.terralink_core.SoundMode
import java.text.DateFormat
import java.util.Date
import kotlin.math.roundToInt

/** Formatting for peer telemetry (shared rules with the macOS app). */
object PeerTelemetry {
    fun isDirect(p: PeerInfo) = p.hopCount.toInt() <= 1

    /** A direct neighbour reached over a Bluetooth link: messages work, voice doesn't. */
    fun isBluetooth(p: PeerInfo) = isDirect(p) && p.linkKind == LinkKind.BLUETOOTH

    /** A direct neighbour reached over a LoRa radio. */
    fun isLora(p: PeerInfo) = isDirect(p) && p.linkKind == LinkKind.LORA

    /** The route crosses LoRa: short texts only, and replies can take a minute. */
    fun isSlow(p: PeerInfo) = p.slowRoute

    /** Voice needs a direct IP link (Wi-Fi, a hotspot or Wi-Fi Direct). */
    fun canCall(p: PeerInfo) = isDirect(p) && p.linkKind == LinkKind.IP

    const val VOICE_NEEDS_WIFI = "Voice calls need Wi-Fi, a hotspot or Wi-Fi Direct"

    /** Whole metres below 10 m, then rounded to 5 m. Null when there is no reading. */
    fun shortDistance(p: PeerInfo): String? {
        val m = p.estimatedMeters
        if (!isDirect(p) || m < 0f) return null
        return when {
            m < 1f -> "very close"
            m < 10f -> "~${m.roundToInt()} m"
            else -> "~${(m / 5f).roundToInt() * 5} m"
        }
    }

    fun distanceLabel(p: PeerInfo): String {
        if (!isDirect(p)) return "${p.hopCount} hops · " + if (p.slowRoute) "via LoRa" else "out of direct range"
        return when (val d = shortDistance(p)) {
            null -> when {
                isBluetooth(p) -> "Bluetooth · no signal reading"
                isLora(p) -> "LoRa radio link"
                else -> "Direct · no signal reading"
            }
            "very close" -> "Very close (under 1 m)"
            else -> d
        }
    }

    /** "realme · Android 16" (empty for peers on older app versions). */
    fun deviceLabel(p: PeerInfo): String =
        listOf(p.deviceBrand, p.osVersion).filter { it.isNotBlank() }.joinToString(" · ")

    fun deviceName(p: PeerInfo): String =
        listOf(p.deviceBrand, p.deviceModel).filter { it.isNotBlank() }.joinToString(" ").ifBlank { "Unknown" }

    fun hasRssi(p: PeerInfo) = isDirect(p) && p.rssiDbm > -127

    /** "Fair · Bluetooth −80 dBm": how well the peer is reached (its signal bars) and why. */
    fun routeQuality(p: PeerInfo): String {
        val bars = p.signalBars.toInt().coerceIn(0, 3)
        val word = listOf("No route", "Weak", "Fair", "Strong")[bars]
        if (bars == 0) return word
        val why = when {
            isLora(p) -> "LoRa link"
            p.slowRoute -> "${p.hopCount} hops, crosses LoRa"
            !isDirect(p) -> "${p.hopCount} hops"
            isBluetooth(p) -> if (hasRssi(p)) "Bluetooth ${p.rssiDbm} dBm" else "Bluetooth"
            else -> "Wi-Fi"
        }
        return "$word · $why"
    }

    fun signalQuality(rssi: Int): String = when {
        rssi >= -60 -> "Excellent"
        rssi >= -70 -> "Good"
        rssi >= -80 -> "Fair"
        else -> "Weak"
    }

    fun batteryLabel(p: PeerInfo): String {
        val pct = p.batteryPercent.toInt()
        if (pct > 100) return "Not reported"
        return if (p.batteryCharging) "$pct% · Charging" else "$pct%"
    }

    /** "On · 60%", "Vibrate", "Silent", "Do Not Disturb". */
    fun soundLabel(p: PeerInfo): String = soundLabel(p.soundMode, p.volumePercent)

    fun soundLabel(mode: SoundMode, volume: UByte): String {
        val vol = volume.toInt()
        return when (mode) {
            SoundMode.SOUND -> when {
                vol > 100 -> "On"
                vol == 0 -> "Volume 0% · won't hear calls"
                else -> "On · $vol%"
            }
            SoundMode.VIBRATE -> "Vibrate only"
            SoundMode.SILENT -> "Silent"
            SoundMode.DO_NOT_DISTURB -> "Do Not Disturb"
            SoundMode.UNKNOWN -> "Not reported"
        }
    }

    /** True when an incoming call or message will probably not be heard. */
    fun isQuiet(p: PeerInfo): Boolean = isQuiet(p.soundMode, p.volumePercent)

    fun isQuiet(mode: SoundMode, volume: UByte): Boolean = when (mode) {
        SoundMode.VIBRATE, SoundMode.SILENT, SoundMode.DO_NOT_DISTURB -> true
        SoundMode.SOUND -> volume.toInt() == 0
        SoundMode.UNKNOWN -> false
    }

    fun beaconLabel(secs: UInt): String = when {
        secs == 0u -> "Unknown"
        secs <= 5u -> "Emergency · every $secs s"
        secs >= 30u -> "Eco · every $secs s"
        else -> "Every $secs s"
    }

    fun relativeTime(epochSecs: ULong, nowMillis: Long = System.currentTimeMillis()): String {
        if (epochSecs == 0uL) return "—"
        val s = (nowMillis / 1000 - epochSecs.toLong()).coerceAtLeast(0)
        return when {
            s < 10 -> "Just now"
            s < 60 -> "$s s ago"
            s < 3600 -> "${s / 60} min ago"
            s < 86_400 -> "${s / 3600} h ago"
            else -> DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT)
                .format(Date(epochSecs.toLong() * 1000))
        }
    }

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
    val quiet = PeerTelemetry.isQuiet(mode, volume)
    if (!quiet && !(showRinging && mode == SoundMode.SOUND)) return
    val icon = when (mode) {
        SoundMode.VIBRATE -> Icons.Filled.Vibration
        SoundMode.DO_NOT_DISTURB -> Icons.Filled.DoNotDisturbOn
        SoundMode.SOUND -> if (quiet) Icons.AutoMirrored.Filled.VolumeOff else Icons.AutoMirrored.Filled.VolumeUp
        else -> Icons.AutoMirrored.Filled.VolumeOff
    }
    Icon(icon, PeerTelemetry.soundLabel(mode, volume), tint = if (quiet) tl.orange else tl.secondary, modifier = Modifier.size(14.dp))
}

/** Battery glyph + percentage; hidden when the peer does not report a battery. */
@Composable
fun BatteryIndicator(p: PeerInfo, showText: Boolean = true) =
    BatteryIndicator(p.batteryPercent, p.batteryCharging, showText)

@Composable
fun BatteryIndicator(percent: UByte, charging: Boolean, showText: Boolean = true) {
    val pct = percent.toInt()
    if (pct > 100) return
    val color: Color = when {
        charging -> tl.green
        pct <= 15 -> tl.red
        pct <= 30 -> tl.orange
        else -> tl.secondary
    }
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
