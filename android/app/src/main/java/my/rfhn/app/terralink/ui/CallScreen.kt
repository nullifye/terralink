package my.rfhn.app.terralink.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.CallEnd
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MicOff
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.RecordVoiceOver
import androidx.compose.material.icons.filled.Sensors
import androidx.compose.material.icons.filled.SettingsVoice
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import my.rfhn.app.terralink.core.ActiveCall
import my.rfhn.app.terralink.core.NodeRepository
import uniffi.terralink_core.CallMode
import uniffi.terralink_core.CallState
import uniffi.terralink_core.GroupInfo

@Composable
fun CallScreen(call: ActiveCall) {
    val stats by NodeRepository.stats.collectAsStateWithLifecycle()
    val muted by NodeRepository.muted.collectAsStateWithLifecycle()
    val speaker by NodeRepository.speaker.collectAsStateWithLifecycle()
    val ptt by NodeRepository.pttActive.collectAsStateWithLifecycle()
    val talking by NodeRepository.talking.collectAsStateWithLifecycle()
    val participants by NodeRepository.participants.collectAsStateWithLifecycle()
    val groups by NodeRepository.groups.collectAsStateWithLifecycle()
    val group = call.groupId
    // Read here so a rename or a member's new name shows at once.
    val groupInfo = group?.let { groups[it] }
    val remoteTalking = talking.isNotEmpty()
    // Who speaks: the latest of those talking (in a group walkie-talkie anyone can).
    val talker = talking.lastOrNull()?.let { NodeRepository.memberName(it, group) }
    // An incoming group call names the group, then its host; otherwise the group or the other device.
    val name = if (group != null && call.state == CallState.RINGING_INCOMING) {
        "${groupInfo?.name ?: NodeRepository.groupName(group)} · ${NodeRepository.peerName(call.peerId)}"
    } else groupInfo?.name ?: NodeRepository.callTitle(call)
    val isPtt = call.mode == CallMode.PUSH_TO_TALK
    val kind = when {
        group != null && isPtt -> "Group walkie-talkie"
        group != null -> "Group call"
        isPtt -> "Walkie-talkie"
        else -> "Voice call"
    }
    val secs = stats?.durationSecs?.toInt() ?: 0

    DisposableEffect(Unit) { onDispose { NodeRepository.setPtt(false) } }

    Column(
        Modifier.fillMaxSize().background(tl.bg).padding(horizontal = 24.dp, vertical = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Spacer(Modifier.weight(0.5f))
        Box(
            Modifier.size(104.dp).clip(CircleShape)
                .background((if (remoteTalking) tl.green else tl.accent).copy(alpha = 0.16f)),
            contentAlignment = Alignment.Center,
        ) {
            val tint = if (remoteTalking) tl.green else tl.accent
            if (group != null) {
                GroupFigure(tint, Modifier.size(104.dp))
            } else {
                PersonFigure(tint, Modifier.size(104.dp))
            }
        }
        Spacer(Modifier.height(18.dp))
        Text(
            name, color = tl.text, fontSize = 28.sp, fontWeight = FontWeight.Bold,
            textAlign = TextAlign.Center, maxLines = 2, overflow = TextOverflow.Ellipsis,
        )
        Text(
            when (call.state) {
                CallState.RINGING_INCOMING -> "Incoming ${kind.lowercase()}…"
                CallState.RINGING_OUTGOING -> "Connecting… (${kind.lowercase()})"
                CallState.RINGING_REMOTE -> "Ringing… (${kind.lowercase()})"
                CallState.CONNECTED -> "$kind · ${duration(secs)}"
                else -> "Call ended"
            },
            color = tl.secondary, fontSize = 16.sp, modifier = Modifier.padding(top = 4.dp),
        )

        if (call.state == CallState.CONNECTED) {
            Spacer(Modifier.height(24.dp))
            val s = stats
            Row(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(tl.card).padding(vertical = 14.dp),
                horizontalArrangement = Arrangement.SpaceEvenly,
            ) {
                Stat("Duration", duration(secs))
                Stat("Packet loss", s?.let { "%.1f %%".format(it.packetLossPct) } ?: "–")
                Stat("Bitrate", s?.let { "%.1f kbps".format(it.bitrateKbps) } ?: "–")
                Stat("Buffer", s?.let { "${it.bufferMs} ms" } ?: "–")
            }
            s?.transport?.takeIf { it.isNotBlank() }?.let {
                Text(if (it == "Reconnecting") "Reconnecting…" else "Via $it", color = tl.secondary, fontSize = 12.sp, modifier = Modifier.padding(top = 8.dp))
            }
            if (isPtt) {
                Row(Modifier.padding(top = 20.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (remoteTalking) {
                        Icon(Icons.Filled.RecordVoiceOver, null, tint = tl.green, modifier = Modifier.size(16.dp))
                        Spacer(Modifier.width(6.dp))
                    }
                    Text(
                        when {
                            talker != null -> "$talker is talking…"
                            ptt -> "Transmitting…"
                            else -> "Hold the button below to talk"
                        },
                        color = if (remoteTalking) tl.green else tl.secondary, fontSize = 13.sp,
                    )
                }
            }
        }
        if (group != null && participants.isNotEmpty()) {
            Spacer(Modifier.height(16.dp))
            Participants(participants, group, groupInfo, talking, transmitting = ptt)
        }

        Spacer(Modifier.weight(1f))

        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly, verticalAlignment = Alignment.Top) {
            when (call.state) {
                CallState.RINGING_INCOMING -> {
                    RoundAction(Icons.Filled.CallEnd, "Decline", tl.red) { NodeRepository.declineCall() }
                    RoundAction(if (isPtt) Icons.Filled.Sensors else Icons.Filled.Call, "Accept", tl.green) { NodeRepository.acceptCall() }
                }
                CallState.RINGING_OUTGOING, CallState.RINGING_REMOTE ->
                    RoundAction(Icons.Filled.CallEnd, "Cancel", tl.red) { NodeRepository.hangUp() }
                CallState.CONNECTED -> {
                    ToggleAction(if (muted) Icons.Filled.MicOff else Icons.Filled.Mic, if (muted) "Muted" else "Mute", muted) {
                        NodeRepository.setMuted(!muted)
                    }
                    ToggleAction(Icons.AutoMirrored.Filled.VolumeUp, "Speaker", speaker) { NodeRepository.setSpeaker(!speaker) }
                    RoundAction(Icons.Filled.CallEnd, "End", tl.red) { NodeRepository.hangUp() }
                }
                else -> {}
            }
        }
        if (isPtt && call.state == CallState.CONNECTED) {
            // Bottom row: thumb-reach push-to-talk bar.
            Spacer(Modifier.height(24.dp))
            PttControl(ptt)
        }
        Spacer(Modifier.height(20.dp))
    }
}

private fun duration(s: Int) = "%02d:%02d".format(s / 60, s % 60)

/** Who is in a group call (the host first), with a talking indicator per person. */
@Composable
private fun Participants(ids: List<String>, groupId: String, group: GroupInfo?, talking: Set<String>, transmitting: Boolean) {
    val me = NodeRepository.identity.collectAsStateWithLifecycle().value?.peerId
    Column(
        Modifier.fillMaxWidth().heightIn(max = 220.dp).clip(RoundedCornerShape(14.dp)).background(tl.card)
            .verticalScroll(rememberScrollState()).padding(vertical = 6.dp),
    ) {
        Text(
            "${ids.size} in the call".uppercase(), color = tl.secondary, fontSize = 11.sp, letterSpacing = 0.6.sp,
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 4.dp),
        )
        ids.forEachIndexed { i, id ->
            val speaking = if (id == me) transmitting else id in talking
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    if (speaking) Icons.Filled.RecordVoiceOver else Icons.Filled.Person,
                    if (speaking) "Talking" else null,
                    tint = if (speaking) tl.green else tl.secondary, modifier = Modifier.size(18.dp),
                )
                Spacer(Modifier.width(10.dp))
                Text(
                    group?.members?.firstOrNull { it.peerId == id && !it.isMe }?.displayName?.ifBlank { null }
                        ?: NodeRepository.memberName(id, groupId),
                    color = if (speaking) tl.green else tl.text, fontSize = 15.sp,
                    fontWeight = if (speaking) FontWeight.SemiBold else FontWeight.Normal,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                )
                if (i == 0) {
                    Spacer(Modifier.width(6.dp))
                    Capsule("Host", tl.accent, tl.accent.copy(alpha = 0.16f))
                }
                Spacer(Modifier.weight(1f))
                if (speaking) Text("Talking", color = tl.green, fontSize = 12.sp)
            }
        }
    }
}

@Composable
private fun Stat(label: String, value: String) {
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        Text(value, color = tl.text, fontWeight = FontWeight.SemiBold, fontFamily = FontFamily.Monospace, fontSize = 14.sp)
        Text(label, color = tl.secondary, fontSize = 11.sp)
    }
}

@Composable
private fun RoundAction(icon: ImageVector, label: String, color: Color, onClick: () -> Unit) {
    LabeledColumn(label) {
        FilledIconButton(
            onClick = onClick,
            modifier = Modifier.size(72.dp),
            colors = IconButtonDefaults.filledIconButtonColors(containerColor = color, contentColor = Color.White),
        ) { Icon(icon, label, modifier = Modifier.size(32.dp)) }
    }
}

@Composable
private fun ToggleAction(icon: ImageVector, label: String, on: Boolean, onClick: () -> Unit) {
    LabeledColumn(label) {
        FilledIconButton(
            onClick = onClick,
            modifier = Modifier.size(72.dp),
            colors = IconButtonDefaults.filledIconButtonColors(
                containerColor = if (on) tl.text else tl.card2,
                contentColor = if (on) tl.bg else tl.text,
            ),
        ) { Icon(icon, label, modifier = Modifier.size(30.dp)) }
    }
}

@Composable
private fun PttControl(active: Boolean) {
    Row(
        Modifier.fillMaxWidth().height(80.dp).clip(RoundedCornerShape(20.dp))
            .background(if (active) tl.red else tl.accent)
            .pointerInput(Unit) {
                awaitEachGesture {
                    awaitFirstDown(requireUnconsumed = false)
                    NodeRepository.setPtt(true)
                    waitForUpOrCancellation()
                    NodeRepository.setPtt(false)
                }
            },
        horizontalArrangement = Arrangement.Center,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(if (active) Icons.Filled.SettingsVoice else Icons.Filled.Mic, null, tint = Color.White, modifier = Modifier.size(30.dp))
        Spacer(Modifier.width(10.dp))
        Text(if (active) "TRANSMITTING" else "Hold to Talk", color = Color.White, fontSize = 19.sp, fontWeight = FontWeight.SemiBold)
    }
}
