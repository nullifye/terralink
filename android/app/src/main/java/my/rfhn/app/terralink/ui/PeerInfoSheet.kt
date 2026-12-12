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
import androidx.compose.material.icons.filled.AccountCircle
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
import my.rfhn.app.terralink.core.NodeRepository
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import uniffi.terralink_core.PeerDetails
import kotlin.math.roundToInt

/** iOS-style "contact info" sheet opened from the chat header. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PeerInfoSheet(peerId: String, onDismiss: () -> Unit) {
    val peers by NodeRepository.peers.collectAsStateWithLifecycle()
    val messages by NodeRepository.messages.collectAsStateWithLifecycle()
    val peer = peers[peerId]
    var details by remember { mutableStateOf<PeerDetails?>(null) }
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }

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

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = tl.bg,
    ) {
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 24.dp)) {
            // Header
            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                Icon(Icons.Filled.AccountCircle, null, tint = tl.accent, modifier = Modifier.size(72.dp))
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
                    InfoRow("Device", PeerTelemetry.deviceName(peer))
                    RowDivider(16.dp)
                    InfoRow("System", peer.osVersion.ifBlank { "Unknown" })
                    RowDivider(16.dp)
                    InfoRow("TerraLink", peer.appVersion.ifBlank { "Older version" })
                    RowDivider(16.dp)
                    InfoRow("Battery", PeerTelemetry.batteryLabel(peer), batteryColor(peer.batteryPercent.toInt(), peer.batteryCharging))
                    RowDivider(16.dp)
                    InfoRow("Sound", PeerTelemetry.soundLabel(peer), if (PeerTelemetry.isQuiet(peer)) tl.orange else tl.text)
                }

                SectionHeader("Proximity")
                GroupCard {
                    InfoRow("Distance", PeerTelemetry.distanceLabel(peer))
                    RowDivider(16.dp)
                    InfoRow(
                        "Signal",
                        if (PeerTelemetry.hasRssi(peer)) "${peer.rssiDbm} dBm · ${PeerTelemetry.signalQuality(peer.rssiDbm.toInt())}"
                        else if (PeerTelemetry.isDirect(peer)) "No Bluetooth reading" else "Relayed",
                    )
                }
                SectionFooter("Estimated from Bluetooth signal strength. Walls, bodies and pockets can make a peer look farther away than it is.")

                SectionHeader("Network")
                GroupCard {
                    InfoRow(
                        "Route",
                        if (PeerTelemetry.isBluetooth(peer)) "Bluetooth link · voice needs Wi-Fi"
                        else if (PeerTelemetry.isLora(peer)) "LoRa radio link · text only"
                        else if (peer.slowRoute) "Via mesh and LoRa · ${peer.hopCount} hops · text only"
                        else if (PeerTelemetry.isDirect(peer)) "Direct P2P" + (if (peer.ipAddress.isNotBlank()) " · ${peer.ipAddress}:${peer.port}" else "")
                        else "Via mesh · ${peer.hopCount} hops",
                    )
                    RowDivider(16.dp)
                    InfoRow("Route quality", PeerTelemetry.routeQuality(peer))
                    RowDivider(16.dp)
                    InfoRow("Their network", peer.networkMode.ifBlank { "Unknown" })
                    RowDivider(16.dp)
                    InfoRow("Latency", details?.rttMs?.let { "~${it.roundToInt()} ms" } ?: "— (send a message)")
                    RowDivider(16.dp)
                    InfoRow(
                        "Relay reach",
                        if (peer.reachablePeers.toInt() == 0) "—"
                        else "${peer.directNeighbors} direct · reaches ${peer.reachablePeers}",
                    )
                    RowDivider(16.dp)
                    InfoRow("Beacon", PeerTelemetry.beaconLabel(peer.beaconIntervalSecs))
                    RowDivider(16.dp)
                    InfoRow("Last seen", PeerTelemetry.relativeTime(peer.lastSeenEpoch, now))
                    RowDivider(16.dp)
                    InfoRow("Nearby since", PeerTelemetry.relativeTime(peer.firstSeenEpoch, now))
                }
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

            val known by NodeRepository.known.collectAsStateWithLifecycle()
            val k = known.firstOrNull { it.peerId == peerId }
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
            }
        }
    }
}

@Composable
private fun batteryColor(pct: Int, charging: Boolean): Color = when {
    pct > 100 -> tl.secondary
    charging -> tl.green
    pct <= 15 -> tl.red
    pct <= 30 -> tl.orange
    else -> tl.text
}

@Composable
private fun InfoRow(label: String, value: String, valueColor: Color = tl.text) {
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
