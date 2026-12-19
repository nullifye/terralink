package my.rfhn.app.terralink.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Block
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.MoreHoriz
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material.icons.outlined.Shield
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import my.rfhn.app.terralink.core.NodeRepository
import uniffi.terralink_core.SavedPeerRecord
import uniffi.terralink_core.SoundMode

/** Trust / block menu items for a peer (shared by Nearby, Known devices and the chat). */
fun trustMenuItems(peerId: String, trusted: Boolean, blocked: Boolean, onBlockRequest: () -> Unit): List<IosMenuItem> =
    buildList {
        if (!blocked) {
            add(
                IosMenuItem(
                    if (trusted) "Remove from trusted" else "Mark as trusted",
                    if (trusted) "Rate limits apply again" else "Can always message and call you",
                    if (trusted) Icons.Outlined.Shield else Icons.Filled.Shield,
                ) { NodeRepository.setTrusted(peerId, !trusted) },
            )
        }
        add(
            IosMenuItem(
                if (blocked) "Unblock" else "Block",
                if (blocked) "Show them and accept their messages" else "Hide them and drop their messages",
                Icons.Filled.Block,
                destructive = !blocked,
            ) { if (blocked) NodeRepository.setBlocked(peerId, false) else onBlockRequest() },
        )
    }

/** Confirmation before blocking (iOS-style alert). */
@Composable
fun BlockConfirm(peerId: String, onDismiss: () -> Unit) {
    val name = NodeRepository.peerName(peerId)
    IosAlert(
        title = "Block $name?",
        message = "You won't see them or receive their messages, broadcasts or calls. " +
            "Your phone still relays their traffic for other people in the mesh.",
        onDismiss = onDismiss,
        actions = listOf(
            AlertAction("Cancel", onClick = onDismiss),
            AlertAction("Block", bold = true, destructive = true) {
                NodeRepository.setBlocked(peerId, true)
                onDismiss()
            },
        ),
    )
}

@Composable
fun TrustBadges(k: SavedPeerRecord?) {
    if (k == null) return
    Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
        if (k.hasRequest && !k.isBlocked) Capsule("Request", tl.accent, tl.accent.copy(alpha = 0.16f))
        // The same shield as a trusted peer in Nearby.
        if (k.isTrusted) Icon(Icons.Filled.Shield, "Trusted", tint = tl.green, modifier = Modifier.size(14.dp))
        if (k.isBlocked) Capsule("Blocked", tl.red, tl.red.copy(alpha = 0.16f))
    }
}

/** "KNOWN DEVICES" home section: peers seen before that are not nearby right now. */
@Composable
fun KnownDevicesSection(onOpen: (String) -> Unit) {
    val known by NodeRepository.known.collectAsStateWithLifecycle()
    val peers by NodeRepository.peers.collectAsStateWithLifecycle()
    val offline = known.filter { it.peerId !in peers }
    if (offline.isEmpty()) return
    var showAll by remember { mutableStateOf(false) }
    val shown = if (showAll) offline else offline.take(8)
    SectionHeader("Known devices (${offline.size})")
    GroupCard {
        shown.forEachIndexed { i, k ->
            if (i > 0) RowDivider()
            KnownRow(k, onOpen)
        }
        if (offline.size > shown.size) {
            RowDivider()
            Text(
                "Show all ${offline.size}", color = tl.accent, fontSize = 15.sp,
                modifier = Modifier.fillMaxWidth().clickable { showAll = true }.padding(16.dp),
            )
        }
    }
    SectionFooter("Offline peers you've seen before. Trusted peers can always reach you; blocked peers are hidden.")
}

@Composable
private fun KnownRow(k: SavedPeerRecord, onOpen: (String) -> Unit) {
    var menu by remember { mutableStateOf(false) }
    var confirmBlock by remember { mutableStateOf(false) }
    if (confirmBlock) BlockConfirm(k.peerId) { confirmBlock = false }
    val name = k.displayName.ifBlank { "Peer ${k.peerId.take(6)}" }
    Row(
        Modifier.fillMaxWidth().clickable { onOpen(k.peerId) }.padding(start = 14.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val tile: @Composable () -> Unit = {
            IconTile(
                if (k.isBlocked) Icons.Filled.Block else Icons.Filled.History,
                when {
                    k.isBlocked -> tl.red
                    k.isTrusted -> tl.green
                    else -> tl.secondary
                },
            )
        }
        // A blocked peer keeps the block tile; others show their last known profile icon.
        if (k.isBlocked) tile() else ProfileAvatar(k.avatar, 34.dp, fallback = tile)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    name, color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                )
                Spacer(Modifier.width(6.dp))
                TrustBadges(k)
            }
            val seen = if (k.connectionCount > 1u) " · ${k.connectionCount}×" else ""
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    "~${PeerTelemetry.relativeTime(k.lastSeenEpoch).replaceFirstChar { it.lowercase() }}$seen",
                    color = tl.secondary, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                // Last known battery and ringer, as they were when the device was last heard.
                if (k.batteryPercent.toInt() <= 100) {
                    Spacer(Modifier.width(8.dp))
                    BatteryIndicator(k.batteryPercent, k.batteryCharging)
                }
                if (k.soundMode != SoundMode.UNKNOWN) {
                    Spacer(Modifier.width(6.dp))
                    SoundIndicator(k.soundMode, k.volumePercent, showRinging = true)
                }
            }
        }
        Box {
            IconButton(onClick = { menu = true }) { Icon(Icons.Filled.MoreHoriz, "Trust and block", tint = tl.accent) }
            IosMenu(
                expanded = menu,
                onDismiss = { menu = false },
                items = trustMenuItems(k.peerId, k.isTrusted, k.isBlocked) { confirmBlock = true },
            )
        }
    }
}

/** Banner under the chat header for message requests and blocked peers. */
@Composable
fun ChatTrustBanner(peerId: String) {
    val known by NodeRepository.known.collectAsStateWithLifecycle()
    val k = known.firstOrNull { it.peerId == peerId } ?: return
    var confirmBlock by remember { mutableStateOf(false) }
    if (confirmBlock) BlockConfirm(peerId) { confirmBlock = false }
    val name = NodeRepository.peerName(peerId)
    val (text, actions) = when {
        k.isBlocked -> "You blocked $name. Their messages and calls don't reach you; yours stay queued." to
            listOf("Unblock" to { NodeRepository.setBlocked(peerId, false) })
        k.hasRequest && !k.isTrusted -> "Message request: $name isn't one of your trusted peers. Their messages arrive silently." to
            listOf("Trust" to { NodeRepository.setTrusted(peerId, true) }, "Block" to { confirmBlock = true })
        else -> return
    }
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp)
            .clip(RoundedCornerShape(12.dp)).background(tl.card).padding(12.dp),
    ) {
        Text(text, color = tl.text, fontSize = 13.sp)
        Row(Modifier.padding(top = 8.dp), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            actions.forEach { (label, action) ->
                Text(
                    label, fontSize = 15.sp, fontWeight = FontWeight.SemiBold,
                    color = if (label == "Block") tl.red else tl.accent,
                    modifier = Modifier.clickable(onClick = action).padding(vertical = 4.dp),
                )
            }
        }
    }
}

/** "Trust" card for the peer info sheet. */
@Composable
fun TrustCard(peerId: String, trusted: Boolean, blocked: Boolean) {
    var confirmBlock by remember { mutableStateOf(false) }
    if (confirmBlock) BlockConfirm(peerId) { confirmBlock = false }
    SectionHeader("Trust")
    GroupCard {
        if (!blocked) {
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Filled.Shield, null, tint = tl.green, modifier = Modifier.size(20.dp))
                Spacer(Modifier.width(12.dp))
                Text("Trusted peer", color = tl.text, fontSize = 15.sp, modifier = Modifier.weight(1f))
                Switch(
                    checked = trusted,
                    onCheckedChange = { NodeRepository.setTrusted(peerId, it) },
                    colors = SwitchDefaults.colors(checkedTrackColor = tl.green),
                )
            }
            RowDivider(16.dp)
        }
        Text(
            if (blocked) "Unblock" else "Block",
            color = if (blocked) tl.accent else tl.red, fontSize = 15.sp,
            modifier = Modifier.fillMaxWidth()
                .clickable { if (blocked) NodeRepository.setBlocked(peerId, false) else confirmBlock = true }
                .padding(16.dp),
        )
    }
    SectionFooter(
        if (blocked) "Blocked: their messages, broadcasts and calls don't reach you. You still relay their traffic for others."
        else "Trusted peers skip spam limits, can reach you in Trusted Peers Only mode, and can make this device " +
            "sound with Ring and SOS.",
    )
}
