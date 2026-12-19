package my.rfhn.app.terralink.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.DirectionsRun
import androidx.compose.material.icons.automirrored.filled.VolumeOff
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.NotificationsActive
import androidx.compose.material.icons.filled.Sos
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import my.rfhn.app.terralink.core.AlertCenter
import my.rfhn.app.terralink.core.NodeRepository
import uniffi.terralink_core.AlertKind
import uniffi.terralink_core.CallMode
import uniffi.terralink_core.LoudAlert

private fun title(a: LoudAlert, sounding: Boolean) = when {
    a.kind == AlertKind.SOS -> "SOS from ${a.name}"
    sounding -> "${a.name} is ringing this device"
    else -> "${a.name} rang this device"
}

/** A Ring or an SOS from someone trusted, over everything else. */
@Composable
fun AlertScreen(alert: LoudAlert, more: Int, onChat: () -> Unit) {
    val sounding by AlertCenter.sounding.collectAsStateWithLifecycle()
    val sounds = sounding?.let { it.peerId == alert.peerId && it.id == alert.id } == true
    val sos = alert.kind == AlertKind.SOS
    val tint = if (sos) tl.red else tl.accent
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(Unit) {
        while (true) {
            delay(5_000)
            now = System.currentTimeMillis()
        }
    }

    Column(
        // Taps must not reach the screen underneath.
        Modifier.fillMaxSize().background(tl.bg).pointerInput(Unit) {}.padding(horizontal = 24.dp, vertical = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Column(
            Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Spacer(Modifier.height(48.dp))
            Box(
                Modifier.size(120.dp).clip(CircleShape).background(tint.copy(alpha = 0.16f)),
                contentAlignment = Alignment.Center,
            ) {
                Icon(if (sos) Icons.Filled.Sos else Icons.Filled.NotificationsActive, null, tint = tint, modifier = Modifier.size(64.dp))
            }
            Spacer(Modifier.height(20.dp))
            Text(
                title(alert, sounds), color = tl.text, fontSize = 28.sp, fontWeight = FontWeight.Bold,
                textAlign = TextAlign.Center, maxLines = 3, overflow = TextOverflow.Ellipsis,
            )
            Text(
                (if (sos) "They need help" else "So that you or this device can be found") +
                    " · ${PeerTelemetry.relativeTime(alert.startedEpoch, now)}",
                color = tl.secondary, fontSize = 16.sp, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 6.dp),
            )
            if (sos) {
                Spacer(Modifier.height(24.dp))
                val loc = alert.location
                if (loc != null) {
                    Box(Modifier.clip(RoundedCornerShape(14.dp)).background(tl.card).padding(8.dp)) { LocationCard(loc, alert.name) }
                } else {
                    Text("No location yet. It shows here when it arrives.", color = tl.secondary, fontSize = 14.sp, textAlign = TextAlign.Center)
                }
            }
            if (more > 0) {
                Text(
                    "$more more alert${if (more == 1) "" else "s"} waiting", color = tl.secondary, fontSize = 13.sp,
                    modifier = Modifier.padding(top = 20.dp),
                )
            }
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly, verticalAlignment = Alignment.Top) {
            if (sos) {
                RoundAction(Icons.AutoMirrored.Filled.DirectionsRun, "On my way", tl.green) {
                    AlertCenter.onMyWay(alert)
                    onChat()
                }
                RoundAction(Icons.Filled.Call, "Call", tl.accent) {
                    AlertCenter.hush()
                    NodeRepository.placeCall(alert.peerId, CallMode.FULL_DUPLEX)
                }
                // Quiet first, with the alert still there to act on; then it goes away.
                if (sounds) RoundAction(Icons.AutoMirrored.Filled.VolumeOff, "Silence", tl.red) { AlertCenter.hush() }
                else RoundAction(Icons.AutoMirrored.Filled.VolumeOff, "Close", tl.secondary) { AlertCenter.silence(alert) }
            } else {
                RoundAction(Icons.Filled.Stop, if (sounds) "Stop" else "Close", if (sounds) tl.red else tl.secondary) { AlertCenter.silence(alert) }
            }
        }
        Spacer(Modifier.height(28.dp))
    }
}

/** During a call: the call keeps the screen, and this says what came in. */
@Composable
fun AlertBanner(alert: LoudAlert, modifier: Modifier = Modifier) {
    Row(
        modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp).clip(RoundedCornerShape(14.dp))
            .background(if (alert.kind == AlertKind.SOS) tl.red else tl.accent).padding(start = 14.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            if (alert.kind == AlertKind.SOS) Icons.Filled.Sos else Icons.Filled.NotificationsActive, null,
            tint = Color.White, modifier = Modifier.size(22.dp),
        )
        Spacer(Modifier.width(10.dp))
        Text(
            title(alert, sounding = true), color = Color.White, fontSize = 15.sp, fontWeight = FontWeight.SemiBold,
            maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
        )
        // An SOS stays, and shows in full after the call.
        if (alert.kind == AlertKind.RING) {
            TextButton(onClick = { AlertCenter.silence(alert) }) { Text("Stop", color = Color.White, fontWeight = FontWeight.SemiBold) }
        }
    }
}
