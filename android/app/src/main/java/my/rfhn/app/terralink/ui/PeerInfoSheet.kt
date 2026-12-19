package my.rfhn.app.terralink.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.foundation.clickable
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.launch
import androidx.compose.material.icons.filled.VerifiedUser
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import my.rfhn.app.terralink.core.AlertCenter
import my.rfhn.app.terralink.core.Channel
import my.rfhn.app.terralink.core.NodeRepository
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import uniffi.terralink_core.AlertKind
import uniffi.terralink_core.AlertState
import uniffi.terralink_core.PeerDetails
import uniffi.terralink_core.alertStateLabel
import kotlin.math.roundToInt

/** iOS-style "contact info" sheet opened from the chat header. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PeerInfoSheet(peerId: String, onDismiss: () -> Unit) {
    val peers by NodeRepository.peers.collectAsStateWithLifecycle()
    val messages by NodeRepository.messages.collectAsStateWithLifecycle()
    val peer = peers[peerId]
    val known by NodeRepository.known.collectAsStateWithLifecycle()
    val k = known.firstOrNull { it.peerId == peerId }
    var details by remember { mutableStateOf<PeerDetails?>(null) }
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    var deletingChat by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()

    // Reload on this peer's updates and on new chat entries; never polls the core.
    LaunchedEffect(peerId, peer?.lastSeenEpoch, messages[peerId]?.size) {
        details = withContext(Dispatchers.IO) { NodeRepository.peerDetails(peerId) }
    }
    // Relative times tick only while the sheet is open.
    LaunchedEffect(Unit) {
        while (true) {
            delay(1_000)
            now = System.currentTimeMillis()
        }
    }

    if (deletingChat) {
        DeleteChatAlert(
            "Delete this chat?", "All messages and calls in this chat are removed from this device only.",
            onDismiss = { deletingChat = false },
        ) {
            scope.launch {
                NodeRepository.deleteChat(Channel.Peer(peerId))?.join()
                details = withContext(Dispatchers.IO) { NodeRepository.peerDetails(peerId) }
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = tl.bg,
    ) {
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 24.dp)) {
            // Header
            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                ProfileAvatar(peer?.avatar?.takeIf { it.toInt() != 0 } ?: k?.avatar ?: 0u, 72.dp, fraction = 20f / 24f)
                Spacer(Modifier.height(6.dp))
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        NodeRepository.peerName(peerId), color = tl.text, fontSize = 22.sp,
                        fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    )
                    if (details?.verified == true) {
                        Spacer(Modifier.width(6.dp))
                        Icon(Icons.Filled.VerifiedUser, "Verified", tint = tl.green, modifier = Modifier.size(20.dp))
                    }
                }
                Spacer(Modifier.height(4.dp))
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (peer != null) PeerBadge(peer) else Capsule("Out of range", tl.secondary, tl.secondary.copy(alpha = 0.16f))
                    if (peer != null) BatteryIndicator(peer)
                    if (peer != null) SoundIndicator(peer)
                }
                Text(
                    peerId.chunked(8).joinToString(" "), color = tl.secondary, fontSize = 11.sp,
                    fontFamily = FontFamily.Monospace, modifier = Modifier.padding(top = 6.dp),
                )
            }

            if (peer != null) {
                SectionHeader("Device")
                GroupCard {
                    InfoRow("Device", peer.status.deviceName)
                    RowDivider(16.dp)
                    InfoRow("System", peer.osVersion.ifBlank { "Unknown" })
                    RowDivider(16.dp)
                    InfoRow("TerraLink", peer.appVersion.ifBlank { "Older version" })
                    RowDivider(16.dp)
                    InfoRow("Battery", peer.status.batteryLabel, PeerTelemetry.batteryColor(peer.status.batteryLevel, normal = tl.text))
                    RowDivider(16.dp)
                    InfoRow("Sound", peer.status.soundLabel, if (peer.status.isQuiet) tl.orange else tl.text)
                }

                SectionHeader("Proximity")
                GroupCard {
                    InfoRow("Distance", peer.status.distanceLabel)
                    RowDivider(16.dp)
                    InfoRow("Signal", peer.status.signalLabel)
                }
                SectionFooter("Estimated from Bluetooth signal strength. Walls, bodies and pockets can make a peer look farther away than it is.")

                SectionHeader("Network")
                GroupCard {
                    InfoRow("Route", peer.status.routeLabel)
                    RowDivider(16.dp)
                    InfoRow("Route quality", peer.status.routeQuality)
                    RowDivider(16.dp)
                    InfoRow("Their network", peer.networkMode.ifBlank { "Unknown" })
                    RowDivider(16.dp)
                    InfoRow("Latency", details?.rttMs?.let { "~${it.roundToInt()} ms" } ?: "— (send a message or ping)")
                    RowDivider(16.dp)
                    InfoRow(
                        "Relay reach",
                        if (peer.reachablePeers.toInt() == 0) "—"
                        else "${peer.directNeighbors} direct · reaches ${peer.reachablePeers}",
                    )
                    RowDivider(16.dp)
                    InfoRow("Beacon", peer.status.beaconLabel)
                    RowDivider(16.dp)
                    InfoRow("Last seen", PeerTelemetry.relativeTime(peer.lastSeenEpoch, now))
                    RowDivider(16.dp)
                    InfoRow("Nearby since", PeerTelemetry.relativeTime(peer.firstSeenEpoch, now))
                }

                PingSection(peerId)
                if (k?.isTrusted == true && !k.isBlocked) RingSection(peerId)
            }

            SectionHeader("Security")
            GroupCard {
                val d = details
                val sn = d?.safetyNumber
                Column(Modifier.fillMaxWidth().padding(16.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text("Safety number", color = tl.secondary, fontSize = 13.sp)
                    Spacer(Modifier.height(8.dp))
                    if (sn != null) {
                        val groups = sn.split(" ")
                        SelectionContainer {
                            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                                groups.chunked(3).forEach { line ->
                                    Text(
                                        line.joinToString("   "), color = tl.text, fontSize = 20.sp,
                                        fontFamily = FontFamily.Monospace, letterSpacing = 1.sp,
                                    )
                                }
                            }
                        }
                    } else {
                        Text(
                            "Not available yet", color = tl.secondary, fontSize = 15.sp,
                        )
                    }
                }
                if (sn != null) {
                    RowDivider(16.dp)
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text("Mark as verified", color = tl.text, fontSize = 15.sp, modifier = Modifier.weight(1f))
                        Switch(
                            checked = d.verified,
                            onCheckedChange = { v ->
                                if (NodeRepository.setPeerVerified(peerId, v)) details = d.copy(verified = v)
                            },
                            colors = SwitchDefaults.colors(checkedTrackColor = tl.green),
                        )
                    }
                }
            }
            SectionFooter(
                if (details?.safetyNumber != null)
                    "Compare this number with the one on ${NodeRepository.peerName(peerId)}'s screen, in person. " +
                        "If they match, your messages and calls are encrypted end to end with that device."
                else "Appears after the first encrypted message or emergency broadcast from this peer.",
            )

            TrustCard(peerId, trusted = k?.isTrusted ?: (details?.trusted == true), blocked = k?.isBlocked ?: (details?.blocked == true))

            SectionHeader("History")
            GroupCard {
                val d = details
                InfoRow("First contact", d?.firstContactEpoch?.let { PeerTelemetry.dateTime(it) } ?: "No messages yet")
                RowDivider(16.dp)
                InfoRow("Messages", d?.let { "${it.messagesSent} sent · ${it.messagesReceived} received" } ?: "—")
                RowDivider(16.dp)
                InfoRow("Calls", d?.calls?.toString() ?: "—")
                val count = k?.connectionCount ?: d?.connectionCount ?: 0u
                if (count > 0u) {
                    RowDivider(16.dp)
                    InfoRow("Encounters", "Seen $count×" + (d?.knownSinceEpoch?.let { " since ${PeerTelemetry.dateTime(it)}" } ?: ""))
                }
                RowDivider(16.dp)
                val any = d != null && d.messagesSent + d.messagesReceived + d.calls > 0u
                Text(
                    "Delete chat", color = if (any) tl.red else tl.secondary, fontSize = 15.sp,
                    modifier = Modifier.fillMaxWidth().clickable(enabled = any) { deletingChat = true }
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                )
            }
            SectionFooter("Deleting the chat removes its messages and calls from this device only.")
        }
    }
}

/** The question before a chat's messages go from this device. */
@Composable
fun DeleteChatAlert(title: String, message: String, onDismiss: () -> Unit, onDelete: () -> Unit) {
    IosAlert(
        title = title,
        message = message,
        onDismiss = onDismiss,
        actions = listOf(
            AlertAction("Cancel", onClick = onDismiss),
            AlertAction("Delete", bold = true, destructive = true) {
                onDismiss()
                onDelete()
            },
        ),
    )
}

@Composable
fun InfoRow(label: String, value: String, valueColor: Color = tl.text) {
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, color = tl.text, fontSize = 15.sp)
        Spacer(Modifier.width(12.dp))
        Text(
            value, color = if (valueColor == tl.text) tl.secondary else valueColor, fontSize = 15.sp,
            textAlign = TextAlign.End, modifier = Modifier.weight(1f),
        )
    }
}

/** "Ping": a round trip to the peer, one row each for the time, the hops each way, the route and signal. */
@Composable
private fun PingSection(peerId: String) {
    val scope = rememberCoroutineScope()
    var pinging by remember(peerId) { mutableStateOf(false) }
    var rows by remember(peerId) { mutableStateOf<List<Pair<String, String>>>(emptyList()) }
    SectionHeader("Ping")
    GroupCard {
        rows.forEach { (label, value) ->
            InfoRow(label, value)
            RowDivider(16.dp)
        }
        Row(
            Modifier.fillMaxWidth()
                .clickable(enabled = !pinging) {
                    pinging = true
                    scope.launch {
                        rows = withContext(Dispatchers.IO) { NodeRepository.ping(peerId) }
                        pinging = false
                    }
                }
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (pinging) {
                CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp, color = tl.secondary)
                Spacer(Modifier.width(8.dp))
                Text("Pinging…", color = tl.secondary, fontSize = 15.sp)
            } else {
                Text(if (rows.isEmpty()) "Ping" else "Ping again", color = tl.accent, fontSize = 15.sp)
            }
        }
    }
    SectionFooter("Sends an encrypted ping and times the answer.")
}

/** "Ring": makes a trusted person's device sound, and shows what became of it. */
@Composable
private fun RingSection(peerId: String) {
    val rings by AlertCenter.rings.collectAsStateWithLifecycle()
    val state = rings[peerId]
    var problem by remember(peerId) { mutableStateOf<String?>(null) }
    val ringing = problem == null && (state == AlertState.WAITING || state == AlertState.SOUNDING)
    SectionHeader("Ring")
    GroupCard {
        (problem ?: state?.let { alertStateLabel(AlertKind.RING, it) })?.let {
            Text(it, color = tl.secondary, fontSize = 15.sp, modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp))
            RowDivider(16.dp)
        }
        Text(
            if (ringing) "Stop ringing" else if (state == null && problem == null) "Ring" else "Ring again",
            color = if (ringing) tl.red else tl.accent, fontSize = 15.sp,
            modifier = Modifier.fillMaxWidth()
                .clickable { if (ringing) AlertCenter.stopRing(peerId) else problem = AlertCenter.ring(peerId) }
                .padding(horizontal = 16.dp, vertical = 12.dp),
        )
    }
    SectionFooter("Makes their device sound at full volume for up to a minute, even on silent, so that it or they can be found.")
}
