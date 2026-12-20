package my.rfhn.app.terralink.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Bluetooth
import androidx.compose.material.icons.filled.CellTower
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Error
import androidx.compose.material.icons.filled.Inbox
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material.icons.filled.Wifi
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.BaselineShift
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import my.rfhn.app.terralink.core.Connectivity
import my.rfhn.app.terralink.core.ConnectivityInfo
import my.rfhn.app.terralink.core.NodeRepository
import uniffi.terralink_core.DeliveryStatus
import uniffi.terralink_core.GroupReceipts

/** "TerraLink ⁰·³·⁰": app name with the version as a small superscript. */
@Composable
fun AppTitle(fontSize: TextUnit, modifier: Modifier = Modifier) {
    val version = NodeRepository.appVersion
    val secondary = tl.secondary
    Text(
        buildAnnotatedString {
            append("TerraLink")
            if (version.isNotBlank()) {
                withStyle(
                    SpanStyle(
                        fontSize = fontSize * 0.42f,
                        fontWeight = FontWeight.Medium,
                        color = secondary,
                        baselineShift = BaselineShift.Superscript,
                    ),
                ) { append(" $version") }
            }
        },
        color = tl.text, fontSize = fontSize, fontWeight = FontWeight.Bold, modifier = modifier,
    )
}

/** Grouped-list section caption (“PINNED”, “NEARBY (3)”). */
@Composable
fun SectionHeader(text: String) {
    Text(
        text.uppercase(),
        color = tl.secondary,
        fontSize = 12.sp,
        letterSpacing = 0.6.sp,
        modifier = Modifier.padding(start = 32.dp, end = 32.dp, top = 22.dp, bottom = 6.dp),
    )
}

/** Caption under a grouped card. */
@Composable
fun SectionFooter(text: String, color: Color = tl.secondary) {
    Text(text, color = color, fontSize = 12.sp, modifier = Modifier.padding(start = 32.dp, end = 32.dp, top = 6.dp))
}

/** Rounded inset card holding list rows. */
@Composable
fun GroupCard(content: @Composable ColumnScope.() -> Unit) {
    Column(
        Modifier.padding(horizontal = 16.dp).fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(tl.card),
        content = content,
    )
}

@Composable
fun RowDivider(start: Dp = 62.dp) {
    HorizontalDivider(Modifier.padding(start = start), thickness = 0.5.dp, color = tl.separator)
}

/** Coloured rounded-square icon, like macOS/iOS settings rows. */
@Composable
fun IconTile(icon: ImageVector, tint: Color, size: Dp = 34.dp) {
    Box(
        Modifier.size(size).clip(RoundedCornerShape(size / 4)).background(tint.copy(alpha = 0.16f)),
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(size * 0.58f))
    }
}

@Composable
fun Capsule(text: String, fg: Color, bg: Color) {
    Box(Modifier.clip(RoundedCornerShape(50)).background(bg).padding(horizontal = 6.dp, vertical = 2.dp)) {
        Text(
            text, color = fg, fontSize = 10.sp, fontWeight = FontWeight.SemiBold,
            // Tight line box: the default line height made the capsule nearly twice as tall as the text.
            style = TextStyle(
                lineHeight = 12.sp,
                lineHeightStyle = LineHeightStyle(LineHeightStyle.Alignment.Center, LineHeightStyle.Trim.Both),
            ),
        )
    }
}

/**
 * How a peer is reached, as a small coloured icon: Wi-Fi (direct), Bluetooth, LoRa, or the mesh
 * icon with the hop count. The full wording is the content description.
 */
@Composable
fun HopBadge(hops: Int, bluetooth: Boolean = false, lora: Boolean = false, slow: Boolean = false) {
    val c = when {
        lora -> tl.amber
        hops > 1 && slow -> tl.amber
        hops > 1 -> tl.orange
        bluetooth -> tl.indigo
        else -> tl.green
    }
    val (icon, label) = when {
        lora -> Icons.Filled.CellTower to "LoRa"
        hops > 1 && slow -> MeshIcon to "$hops hops via LoRa"
        hops > 1 -> MeshIcon to "$hops hops"
        bluetooth -> Icons.Filled.Bluetooth to "Bluetooth"
        else -> Icons.Filled.Wifi to "Direct"
    }
    Row(
        Modifier.clip(RoundedCornerShape(50)).background(c.copy(alpha = 0.18f))
            .padding(horizontal = 5.dp, vertical = 2.dp)
            .semantics(mergeDescendants = true) { contentDescription = label },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, tint = c, modifier = Modifier.size(12.dp))
        if (hops > 1 && !lora) {
            Spacer(Modifier.width(2.dp))
            Text(
                "$hops", color = c, fontSize = 10.sp, fontWeight = FontWeight.SemiBold,
                style = TextStyle(
                    lineHeight = 12.sp,
                    lineHeightStyle = LineHeightStyle(LineHeightStyle.Alignment.Center, LineHeightStyle.Trim.Both),
                ),
            )
        }
    }
}

/**
 * For list rows, whose icon already shows the route: only a relayed peer's hop count, e.g. "2".
 */
@Composable
fun HopCount(p: uniffi.terralink_core.PeerInfo) {
    val hops = p.hopCount.toInt()
    if (hops <= 1 || p.status.route == uniffi.terralink_core.RouteKind.LORA) return
    val c = if (p.slowRoute) tl.amber else tl.orange
    Box(Modifier.semantics(mergeDescendants = true) { contentDescription = if (p.slowRoute) "$hops hops via LoRa" else "$hops hops" }) {
        Capsule("$hops", c, c.copy(alpha = 0.18f))
    }
}

/** 0–3 bars for how well a peer is reached (worked out by the core from its route). */
@Composable
fun SignalBars(bars: Int, modifier: Modifier = Modifier) {
    val color = when {
        bars >= 3 -> tl.green
        bars == 2 -> tl.orange
        bars == 1 -> tl.red
        else -> tl.secondary
    }
    Row(
        modifier.semantics(mergeDescendants = true) { contentDescription = "Signal $bars of 3" },
        horizontalArrangement = Arrangement.spacedBy(1.5.dp),
        verticalAlignment = Alignment.Bottom,
    ) {
        for (i in 1..3) {
            Box(
                Modifier.width(3.dp).height((3 + i * 3).dp)
                    .clip(RoundedCornerShape(1.dp))
                    .background(if (i <= bars) color else tl.secondary.copy(alpha = 0.3f)),
            )
        }
    }
}

/** HopBadge for a peer. */
@Composable
fun PeerBadge(p: uniffi.terralink_core.PeerInfo) =
    HopBadge(
        p.hopCount.toInt(),
        p.status.route == uniffi.terralink_core.RouteKind.BLUETOOTH,
        p.status.route == uniffi.terralink_core.RouteKind.LORA,
        p.slowRoute,
    )

@Composable
fun UnreadBadge(count: Int, color: Color = tl.accent) {
    if (count > 0) Capsule("$count", Color.White, color)
}

/** A chat bubble icon with the unread count in white inside it. */
@Composable
fun IconWithCount(icon: ImageVector, label: String, tint: Color, count: Int) {
    Box(contentAlignment = Alignment.Center) {
        Icon(icon, if (count > 0) "$label, $count unread" else label, tint = tint, modifier = Modifier.size(26.dp))
        if (count > 0) {
            val text = if (count > 99) "99+" else "$count"
            Text(
                text, color = Color.White, fontWeight = FontWeight.Bold,
                fontSize = if (text.length > 2) 8.sp else if (text.length == 2) 10.sp else 12.sp,
                style = TextStyle(
                    lineHeight = 12.sp,
                    lineHeightStyle = LineHeightStyle(LineHeightStyle.Alignment.Center, LineHeightStyle.Trim.Both),
                ),
                // The bubble's body sits above its tail.
                modifier = Modifier.offset(y = (-1.5).dp),
            )
        }
    }
}

@Composable
fun ConnectivityBadge(conn: ConnectivityInfo) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        val dot = when {
            conn.address != null -> tl.green
            conn.mode == Connectivity.BLUETOOTH_ONLY -> tl.indigo
            else -> tl.orange
        }
        Box(Modifier.size(8.dp).clip(CircleShape).background(dot))
        Text(conn.mode, color = tl.text, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
        conn.address?.let { Text(it, color = tl.secondary, fontSize = 13.sp, fontFamily = FontFamily.Monospace) }
    }
}

/** Queued (clock), then / sent, // delivered, /// read; failed; or kept in a mailbox (tray). */
@Composable
fun StatusMark(status: DeliveryStatus) {
    when (status) {
        DeliveryStatus.PENDING -> Icon(Icons.Filled.Schedule, "Queued", tint = tl.secondary, modifier = Modifier.size(14.dp))
        DeliveryStatus.SENT -> Slashes(1, tl.secondary, "Sent")
        DeliveryStatus.DELIVERED -> Slashes(2, tl.green, "Delivered")
        DeliveryStatus.READ -> Slashes(3, tl.accent, "Read")
        DeliveryStatus.FAILED -> Icon(Icons.Filled.Error, "Not delivered", tint = tl.red, modifier = Modifier.size(14.dp))
        DeliveryStatus.HELD -> Icon(Icons.Filled.Inbox, statusLabel(status), tint = tl.secondary, modifier = Modifier.size(14.dp))
    }
}

/** An own group message: / and how many members have it, // when all do, /// when all read it. */
@Composable
fun GroupMark(r: GroupReceipts) {
    when {
        r.read >= r.members -> Slashes(3, tl.accent, groupStatusLabel(r))
        r.delivered >= r.members -> Slashes(2, tl.green, groupStatusLabel(r))
        else -> {
            Slashes(1, tl.secondary, "Sent")
            Text("${r.delivered} of ${r.members}", color = tl.secondary, fontSize = 11.sp)
        }
    }
}

/** Who has an own group message, in words. */
fun groupStatusLabel(r: GroupReceipts): String = when {
    r.read >= r.members -> "Read by everyone"
    r.delivered >= r.members -> "Delivered to everyone"
    else -> "${r.delivered} of ${r.members} members have it"
}

/** A delivery status in words. */
fun statusLabel(status: DeliveryStatus): String = when (status) {
    DeliveryStatus.PENDING -> "Queued"
    DeliveryStatus.SENT -> "Sent"
    DeliveryStatus.DELIVERED -> "Delivered"
    DeliveryStatus.READ -> "Read"
    DeliveryStatus.FAILED -> "Not delivered"
    DeliveryStatus.HELD -> "In a mailbox"
}

/** Slash heights, left to right: each one is taller than the one before. */
private val slashHeights = floatArrayOf(0.5f, 0.75f, 1f)

/** `count` slashes rising left to right, bottom-aligned, like signal bars. */
@Composable
private fun Slashes(count: Int, color: Color, label: String) {
    val height = 12.dp
    val gap = 4.dp
    val lean = 0.4f // horizontal travel per unit of height
    val stroke = 1.7.dp
    val width = gap * (count - 1) + height * lean + stroke
    Canvas(Modifier.size(width, height).semantics { contentDescription = label }) {
        val pad = stroke.toPx() / 2
        val full = size.height - 2 * pad
        for (i in 0 until count) {
            val h = full * slashHeights[i]
            val x = pad + i * gap.toPx()
            drawLine(
                color, Offset(x, size.height - pad), Offset(x + h * lean, size.height - pad - h),
                strokeWidth = stroke.toPx(), cap = StrokeCap.Round,
            )
        }
    }
}

/** Floating error banner (bottom overlay, like the macOS app). */
@Composable
fun ErrorBanner(modifier: Modifier = Modifier) {
    val error by NodeRepository.error.collectAsStateWithLifecycle()
    val e = error ?: return
    Surface(
        modifier = modifier.padding(16.dp).fillMaxWidth(),
        shape = RoundedCornerShape(12.dp),
        color = tl.card2,
        shadowElevation = 6.dp,
    ) {
        Row(Modifier.padding(start = 14.dp, top = 4.dp, bottom = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Filled.Warning, null, tint = tl.orange, modifier = Modifier.size(20.dp))
            Spacer(Modifier.width(10.dp))
            Text(e, color = tl.text, fontSize = 14.sp, modifier = Modifier.weight(1f))
            IconButton(onClick = { NodeRepository.clearError() }) {
                Icon(Icons.Filled.Close, "Dismiss", tint = tl.secondary)
            }
        }
    }
}

/** Small icon + label column used for call controls. */
@Composable
fun LabeledColumn(label: String, content: @Composable () -> Unit) {
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        content()
        Text(label, color = tl.secondary, fontSize = 12.sp, modifier = Modifier.padding(top = 6.dp))
    }
}
