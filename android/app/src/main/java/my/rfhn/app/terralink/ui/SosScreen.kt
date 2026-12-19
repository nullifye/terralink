package my.rfhn.app.terralink.ui

import android.content.Intent
import android.net.Uri
import android.os.SystemClock
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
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
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.LocationOn
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import my.rfhn.app.terralink.core.AlertCenter
import my.rfhn.app.terralink.core.BackgroundHealth.openScreen
import my.rfhn.app.terralink.core.LocationFix
import my.rfhn.app.terralink.core.NodeRepository
import uniffi.terralink_core.AlertKind
import uniffi.terralink_core.AlertState
import uniffi.terralink_core.alertStateLabel

private const val HOLD_MS = 3_000

/** Sends an SOS to everyone trusted, then shows how each of them stands until "I'm safe". */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SosScreen(onBack: () -> Unit) {
    val sos by AlertCenter.sos.collectAsStateWithLifecycle()
    val known by NodeRepository.known.collectAsStateWithLifecycle()
    val peers by NodeRepository.peers.collectAsStateWithLifecycle()
    val trusted = known.filter { it.isTrusted && !it.isBlocked }
    val scope = rememberCoroutineScope()
    var error by remember { mutableStateOf<String?>(null) }
    var sending by remember { mutableStateOf(false) }
    val active = sos

    Scaffold(
        containerColor = tl.bg,
        contentWindowInsets = WindowInsets(0),
        topBar = {
            TopAppBar(
                windowInsets = WindowInsets(0),
                colors = TopAppBarDefaults.topAppBarColors(containerColor = tl.bg),
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back", tint = tl.accent) }
                },
                title = { Text("SOS", fontWeight = FontWeight.SemiBold, color = tl.text) },
            )
        },
    ) { pad ->
        Column(Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState())) {
            if (active == null) {
                Text(
                    "Makes the devices of everyone you trust sound a siren, even on silent, and sends them a message with your location.",
                    color = tl.secondary, fontSize = 15.sp, modifier = Modifier.padding(horizontal = 32.dp, vertical = 12.dp),
                )
                HoldButton(enabled = trusted.isNotEmpty() && !sending) {
                    sending = true
                    error = null
                    scope.launch {
                        error = AlertCenter.sendSos()
                        sending = false
                    }
                }
            } else {
                Column(Modifier.fillMaxWidth().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text("SOS is active", color = tl.red, fontSize = 24.sp, fontWeight = FontWeight.Bold)
                    Text(
                        "Since ${PeerTelemetry.dateTime(active.startedEpoch)}. It ends when you tap I'm safe, or after 2 hours.",
                        color = tl.secondary, fontSize = 14.sp, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 4.dp, bottom = 16.dp),
                    )
                    Button(
                        onClick = { AlertCenter.endSos() },
                        modifier = Modifier.fillMaxWidth().height(56.dp),
                        shape = RoundedCornerShape(16.dp),
                        colors = ButtonDefaults.buttonColors(containerColor = tl.green, contentColor = Color.White),
                    ) { Text("I'm safe", fontSize = 19.sp, fontWeight = FontWeight.SemiBold) }
                }
            }
            error?.let {
                Text(
                    it, color = tl.red, fontSize = 14.sp, textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 8.dp),
                )
            }

            SectionHeader("Your location")
            GroupCard { LocationRow(active != null, hasLocation = active?.location != null) }

            SectionHeader(if (active != null) "Alerted" else "Who will be alerted (${trusted.size})")
            GroupCard {
                if (active != null) {
                    active.people.forEachIndexed { i, p ->
                        if (i > 0) RowDivider(16.dp)
                        Person(p.name, alertStateLabel(AlertKind.SOS, p.state), stateColor(p.state))
                    }
                    if (active.people.isEmpty()) Person("Nobody yet", "", tl.secondary)
                } else {
                    trusted.forEachIndexed { i, k ->
                        if (i > 0) RowDivider(16.dp)
                        val near = k.peerId in peers
                        Person(
                            NodeRepository.peerName(k.peerId), if (near) "In range" else "Out of range",
                            if (near) tl.green else tl.secondary,
                        )
                    }
                    if (trusted.isEmpty()) {
                        Text(
                            "You don't trust anyone yet. Open someone's info page and switch on Trusted peer.",
                            color = tl.secondary, fontSize = 15.sp, modifier = Modifier.padding(16.dp),
                        )
                    }
                }
            }
            SectionFooter(
                "People out of range are alerted if they come into range while the SOS is active. " +
                    "A device sounds only if its owner trusts you too; everyone gets the message.",
            )
            SectionFooter("TerraLink reaches only TerraLink devices around you. It doesn't replace the emergency services.", tl.orange)
            Spacer(Modifier.height(24.dp))
        }
    }
}

@Composable
private fun stateColor(state: AlertState): Color = when (state) {
    AlertState.ON_MY_WAY -> tl.green
    AlertState.SOUNDING -> tl.accent
    AlertState.TOTAL_SILENCE, AlertState.NO_ANSWER -> tl.orange
    else -> tl.secondary
}

@Composable
private fun Person(name: String, state: String, color: Color) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(Icons.Filled.Shield, null, tint = tl.green, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(10.dp))
        Text(name, color = tl.text, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        Spacer(Modifier.width(10.dp))
        Text(state, color = color, fontSize = 14.sp, textAlign = TextAlign.End, modifier = Modifier.weight(1f))
    }
}

/** Whether a location goes along, and a way to allow it or to try again. */
@Composable
private fun LocationRow(active: Boolean, hasLocation: Boolean) {
    val ctx = LocalContext.current
    val locating by AlertCenter.locating.collectAsStateWithLifecycle()
    var allowed by remember { mutableStateOf(LocationFix.allowed(ctx)) }
    var askedAt by remember { mutableLongStateOf(0L) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { granted ->
        allowed = granted.values.any { it }
        when {
            allowed -> if (active && !hasLocation) AlertCenter.findLocation()
            // It returned at once: Android no longer asks, only its settings can allow it.
            SystemClock.uptimeMillis() - askedAt < 400 -> openScreen(
                ctx, Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", ctx.packageName, null)),
            )
        }
    }
    Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp, top = 8.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(Icons.Filled.LocationOn, null, tint = if (allowed) tl.red else tl.secondary, modifier = Modifier.size(20.dp))
        Spacer(Modifier.width(10.dp))
        Text(
            when {
                hasLocation -> "Sent to the people below"
                !allowed -> "Not allowed for TerraLink: the SOS goes out without it"
                locating == AlertCenter.Locating.SEARCHING -> "Getting your location… It follows by itself."
                active -> "Not found. Try outdoors, and check that location is on."
                else -> "Goes along with the SOS"
            },
            color = tl.text, fontSize = 15.sp, modifier = Modifier.weight(1f).padding(vertical = 8.dp),
        )
        when {
            hasLocation -> {}
            !allowed -> TextButton(onClick = {
                askedAt = SystemClock.uptimeMillis()
                ask.launch(LocationFix.permissions)
            }) { Text("Allow", color = tl.accent) }
            active && locating != AlertCenter.Locating.SEARCHING ->
                TextButton(onClick = { AlertCenter.findLocation() }) { Text("Try Again", color = tl.accent) }
        }
    }
}

/** Held for three seconds, so that it can't go off by accident. */
@Composable
private fun HoldButton(enabled: Boolean, onHeld: () -> Unit) {
    val progress = remember { Animatable(0f) }
    val scope = rememberCoroutineScope()
    val haptics = LocalHapticFeedback.current
    val held by rememberUpdatedState(onHeld)
    var pressed by remember { mutableStateOf(false) }
    val color = if (enabled) tl.red else tl.secondary
    Column(Modifier.fillMaxWidth().padding(vertical = 16.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Box(
            Modifier.size(196.dp)
                .semantics {
                    contentDescription = "Send SOS"
                    // A screen reader's double tap is deliberate, and it can't hold.
                    if (enabled) onClick("Send SOS") { held(); true }
                }
                .pointerInput(enabled) {
                    if (!enabled) return@pointerInput
                    detectTapGestures(onPress = {
                        pressed = true
                        val run = scope.launch {
                            progress.snapTo(0f)
                            progress.animateTo(1f, tween(HOLD_MS, easing = LinearEasing))
                            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                            held()
                        }
                        tryAwaitRelease()
                        pressed = false
                        run.cancel()
                        scope.launch { progress.snapTo(0f) }
                    })
                },
            contentAlignment = Alignment.Center,
        ) {
            val track = color.copy(alpha = 0.25f)
            Canvas(Modifier.fillMaxSize()) {
                val w = 10.dp.toPx()
                val box = Size(size.width - w, size.height - w)
                drawArc(track, 0f, 360f, false, Offset(w / 2, w / 2), box, style = Stroke(w))
                drawArc(color, -90f, 360f * progress.value, false, Offset(w / 2, w / 2), box, style = Stroke(w, cap = StrokeCap.Round))
            }
            Box(Modifier.size(156.dp).clip(CircleShape).background(color), contentAlignment = Alignment.Center) {
                Text("SOS", color = Color.White, fontSize = 44.sp, fontWeight = FontWeight.Bold)
            }
        }
        Text(
            if (pressed) "Keep holding…" else "Hold for 3 seconds to send",
            color = tl.secondary, fontSize = 15.sp, modifier = Modifier.padding(top = 12.dp),
        )
    }
}
