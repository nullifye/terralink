package my.rfhn.app.terralink.ui

import android.provider.Settings
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.State
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.terralink_core.PeerInfo
import uniffi.terralink_core.RouteKind
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.roundToInt
import kotlin.math.sin

/**
 * Places peers for the sonar map: one ring per hop count with this device in the middle,
 * and each peer on a line to the node before it on its route (`routeParent`). Every subtree
 * gets a slice of the circle proportional to its number of leaves, so branches don't cross.
 * Same rules as the macOS `MeshLayout`, except that the first direct peer starts at the top
 * here (chains then run down the screen, with labels beside them) and on the left on the Mac.
 */
object MeshLayout {
    /** Rings drawn even when the mesh is shallower, and the most the core routes over. */
    const val MIN_RINGS = 3
    const val MAX_RINGS = 5
    /** A peer's own children spread over at most this many degrees around it. */
    private const val MAX_CHILD_SECTOR = 150f

    /** `parentId` null = drawn from this device; `angle` in degrees, 0 = east, clockwise. */
    data class Node(val peer: PeerInfo, val parentId: String?, val ring: Int, val angle: Float)

    fun rings(nodes: List<Node>): Int = (nodes.maxOfOrNull { it.ring } ?: 0).coerceIn(MIN_RINGS, MAX_RINGS)

    /** Radius of [ring] (1-based) as a fraction of the outer ring; deeper meshes start further in. */
    fun ringFraction(ring: Int, rings: Int): Float {
        val inner = if (rings <= MIN_RINGS) 0.36f else 0.28f
        return inner + (1 - inner) * (ring - 1) / max(rings - 1, 1)
    }

    fun layout(peers: Collection<PeerInfo>, firstAngle: Float = -90f): List<Node> {
        val byId = peers.associateBy { it.peerId }
        // Trust the parent only while it is a closer peer we can see: no cycles, no dangling lines.
        fun parentOf(p: PeerInfo): String? = p.routeParent.takeIf { id ->
            id.isNotEmpty() && byId[id]?.let { it.hopCount < p.hopCount } == true
        }
        val kids = peers.groupBy(::parentOf)
            .mapValues { (_, v) -> v.sortedWith(compareBy({ it.displayName.lowercase() }, { it.peerId })) }
        val leaves = HashMap<String, Int>()
        fun weight(p: PeerInfo): Int = leaves[p.peerId] ?: (kids[p.peerId]?.sumOf(::weight) ?: 0)
            .coerceAtLeast(1).also { leaves[p.peerId] = it }

        val out = ArrayList<Node>(peers.size)
        fun place(parent: String?, center: Float, sector: Float) {
            val list = kids[parent] ?: return
            val total = list.sumOf(::weight).toFloat()
            var start = center - sector / 2
            for (p in list) {
                val span = sector * weight(p) / total
                val angle = start + span / 2
                out += Node(p, parent, p.hopCount.toInt().coerceIn(1, MAX_RINGS), angle)
                place(p.peerId, angle, min(span, MAX_CHILD_SECTOR))
                start += span
            }
        }
        val roots = kids[null].orEmpty()
        // Full circle around this device, with the first direct peer at `firstAngle`.
        val firstSpan = roots.firstOrNull()?.let { 360f * weight(it) / roots.sumOf(::weight) } ?: 0f
        place(null, firstAngle + 180f - firstSpan / 2, 360f)
        return out
    }

    /** Labels of peers above or below the middle go beside the node: underneath, they would
     *  sit on the next node of a vertical chain. */
    fun labelBeside(n: Node): Boolean = abs(sin(Math.toRadians(n.angle.toDouble()))) > 0.6

    /** "Clinic base" → "CB", "Aisyah" → "A"; emoji-safe. */
    fun initials(name: String): String =
        name.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }.take(2).joinToString("") { w ->
            w.substring(0, Character.charCount(w.codePointAt(0))).uppercase()
        }.ifEmpty { "?" }

    fun subtitle(p: PeerInfo): String = p.status.mapCaption
}

/** Sonar-style map of the mesh. Tapping a peer calls [onOpen] with its id. */
@Composable
fun MeshMap(
    peers: Collection<PeerInfo>,
    unread: Map<String, Int>,
    onOpen: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val nodes = remember(peers) { MeshLayout.layout(peers) }
    val rings = MeshLayout.rings(nodes)
    val context = LocalContext.current
    // Respect "Remove animations": a still map instead of a sweeping one.
    val animate = remember {
        Settings.Global.getFloat(context.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) > 0f
    }
    val sweep: State<Float>? = if (animate) {
        rememberInfiniteTransition(label = "sonar")
            .animateFloat(0f, 360f, infiniteRepeatable(tween(4_000, easing = LinearEasing)), label = "sweep")
    } else null
    val measurer = rememberTextMeasurer()
    val c = tl
    val selfR = 21.dp

    BoxWithConstraints(modifier.fillMaxWidth().aspectRatio(1f)) {
        val density = LocalDensity.current
        val sideDp = if (maxWidth < maxHeight) maxWidth else maxHeight
        // Room for the two label lines under a node on the outer ring.
        val outerDp = sideDp / 2 - 44.dp
        // Nodes shrink when the rings get close, so neighbours on a chain never touch.
        val spacingDp = outerDp * (MeshLayout.ringFraction(2, rings) - MeshLayout.ringFraction(1, rings))
        val nodeR = (spacingDp * 0.42f).coerceIn(10.dp, 17.dp)
        val px = with(density) {
            object {
                val side = sideDp.toPx()
                val outer = outerDp.toPx()
                val node = nodeR.toPx()
                val self = selfR.toPx()
                val gap = 3.dp.toPx()
            }
        }
        val center = Offset(px.side / 2, px.side / 2)
        val pos = nodes.associate { n ->
            val r = px.outer * MeshLayout.ringFraction(n.ring, rings)
            val a = Math.toRadians(n.angle.toDouble())
            n.peer.peerId to center + Offset((cos(a) * r).toFloat(), (sin(a) * r).toFloat())
        }
        fun color(p: PeerInfo) = when (p.status.route) {
            RouteKind.BLUETOOTH -> c.indigo
            RouteKind.LORA, RouteKind.MESH_LORA -> c.amber
            RouteKind.WIFI -> c.green
            RouteKind.MESH -> c.orange
        }

        Canvas(Modifier.fillMaxSize()) {
            val hair = 1.dp.toPx()
            // Hop rings, labelled at the upper right.
            val ringLabel = TextStyle(color = c.secondary.copy(alpha = 0.8f), fontSize = 9.sp)
            for (ring in 1..rings) {
                val r = px.outer * MeshLayout.ringFraction(ring, rings)
                drawCircle(c.separator, radius = r, center = center, style = Stroke(hair))
                val text = measurer.measure(if (ring == 1) "1 hop" else "$ring hops", ringLabel)
                val a = Math.toRadians(-38.0)
                drawText(
                    text,
                    topLeft = center + Offset((cos(a) * r).toFloat() + 3 * hair, (sin(a) * r).toFloat() - text.size.height),
                )
            }

            // Sonar sweep: a fading wedge behind a bright leading edge.
            sweep?.value?.let { a ->
                rotate(a, center) {
                    drawCircle(
                        Brush.sweepGradient(
                            0f to Color.Transparent, 0.82f to Color.Transparent, 1f to c.accent.copy(alpha = 0.16f),
                            center = center,
                        ),
                        radius = px.outer, center = center,
                    )
                }
                val rad = Math.toRadians(a.toDouble())
                drawLine(
                    c.accent.copy(alpha = 0.45f), center,
                    center + Offset((cos(rad) * px.outer).toFloat(), (sin(rad) * px.outer).toFloat()),
                    strokeWidth = 1.5f * hair,
                )
            }

            // Routes: a dotted line from each peer to the node before it.
            val dash = PathEffect.dashPathEffect(floatArrayOf(4 * hair, 5 * hair))
            for (n in nodes) {
                // Bluetooth links to this device in indigo; the hop where a route crosses LoRa in amber.
                val parentSlow = n.parentId?.let { id -> nodes.firstOrNull { it.peer.peerId == id }?.peer?.slowRoute }
                val loraHop = n.peer.status.route == RouteKind.LORA || (n.peer.slowRoute && parentSlow == false)
                val line = when {
                    n.peer.status.route == RouteKind.BLUETOOTH -> c.indigo.copy(alpha = 0.8f)
                    loraHop -> c.amber.copy(alpha = 0.85f)
                    else -> c.accent.copy(alpha = 0.55f)
                }
                drawLine(
                    line, n.parentId?.let(pos::get) ?: center, pos.getValue(n.peer.peerId),
                    strokeWidth = 2 * hair, pathEffect = dash, cap = StrokeCap.Round,
                )
            }

            // A ping ring that spreads out as the sweep passes each peer.
            sweep?.value?.let { a ->
                for (n in nodes) {
                    val since = (((a - n.angle) % 360f) + 360f) % 360f / 360f
                    val k = (1f - since).pow(3)
                    if (k < 0.02f) continue
                    drawCircle(
                        color(n.peer).copy(alpha = 0.55f * k),
                        radius = px.node + 3 * hair + 10 * hair * (1f - k),
                        center = pos.getValue(n.peer.peerId),
                        style = Stroke(2 * hair),
                    )
                }
            }
        }

        // Labels before nodes, so a crowded label never covers a node.
        val halo = Shadow(c.card, blurRadius = 6f)
        val others = pos.values + center
        for (n in nodes) {
            val at = pos.getValue(n.peer.peerId)
            val beside = MeshLayout.labelBeside(n)
            // Narrower only where another node is close; beside labels have the side to themselves.
            val nearest = others.filter { it != at }.minOfOrNull { hypot(it.x - at.x, it.y - at.y) } ?: Float.MAX_VALUE
            val width: Dp = if (beside) 104.dp else with(density) { (nearest - 6.dp.toPx()).toDp() }.coerceIn(48.dp, 96.dp)
            PeerLabel(n.peer, width, beside, halo, Modifier.offset {
                if (beside) IntOffset((at.x + px.node + px.gap).roundToInt(), at.y.roundToInt())
                else IntOffset(at.x.roundToInt(), (at.y + px.node + px.gap).roundToInt())
            })
        }

        // This device.
        Bubble(center, selfR, px.self, c.accent, "You", c.accent, null)
        if (nodes.isEmpty()) {
            Text(
                "Looking for peers…", color = c.secondary, fontSize = 12.sp, textAlign = TextAlign.Center,
                modifier = Modifier.width(160.dp).offset {
                    IntOffset((center.x - with(density) { 80.dp.toPx() }).roundToInt(), (center.y + px.self + 3 * px.gap).roundToInt())
                },
            )
        }

        for (n in nodes) {
            val p = n.peer
            val at = pos.getValue(p.peerId)
            Bubble(
                at, nodeR, px.node, color(p), MeshLayout.initials(p.displayName), c.text,
                "${p.displayName}, ${MeshLayout.subtitle(p)}", avatar = p.avatar,
            ) {
                onOpen(p.peerId)
            }
            val count = unread[p.peerId] ?: 0
            if (count > 0) {
                Box(Modifier.offset { IntOffset((at.x + px.node * 0.45f).roundToInt(), (at.y - px.node - px.gap).roundToInt()) }) {
                    UnreadBadge(count, c.red)
                }
            }
        }
    }
}

/**
 * Name and route next to a peer. [modifier] puts its anchor at the top centre (below the
 * node) or the left middle (beside it). The text gets a halo in the card colour, as on a map,
 * so route lines and the sweep don't run through it.
 */
@Composable
private fun PeerLabel(p: PeerInfo, width: Dp, beside: Boolean, halo: Shadow, modifier: Modifier) {
    Column(
        modifier
            .layout { measurable, constraints ->
                val placeable = measurable.measure(constraints.copy(minWidth = 0, maxWidth = width.roundToPx()))
                layout(0, 0) {
                    if (beside) placeable.place(0, -placeable.height / 2)
                    else placeable.place(-placeable.width / 2, 0)
                }
            }
            .clearAndSetSemantics {},
        horizontalAlignment = if (beside) Alignment.Start else Alignment.CenterHorizontally,
    ) {
        Text(
            p.displayName, color = tl.text, maxLines = 1, overflow = TextOverflow.Ellipsis,
            style = TextStyle(fontSize = 11.sp, fontWeight = FontWeight.SemiBold, shadow = halo),
        )
        Text(
            MeshLayout.subtitle(p), color = tl.secondary, maxLines = 1, overflow = TextOverflow.Ellipsis,
            style = TextStyle(fontSize = 10.sp, shadow = halo),
        )
    }
}

/** A round node with a coloured ring; clickable when [onClick] is set. */
@Composable
private fun Bubble(
    at: Offset,
    radius: Dp,
    radiusPx: Float,
    ring: Color,
    text: String,
    textColor: Color,
    description: String?,
    avatar: UShort = 0u,
    onClick: (() -> Unit)? = null,
) {
    // A profile icon fills the node in its colour, with the glyph in white instead of initials.
    val icon = ProfileIcon.decode(avatar)
    Box(
        Modifier
            .offset { IntOffset((at.x - radiusPx).roundToInt(), (at.y - radiusPx).roundToInt()) }
            .size(radius * 2)
            .clip(CircleShape)
            .background(icon?.let { ProfileIcon.colors[it.second].first } ?: tl.card)
            .border(2.dp, ring, CircleShape)
            .then(if (onClick != null) Modifier.clickable(onClickLabel = "Open chat", onClick = onClick) else Modifier)
            .then(if (description != null) Modifier.semantics { contentDescription = description } else Modifier),
        contentAlignment = Alignment.Center,
    ) {
        if (icon != null) {
            androidx.compose.material3.Icon(ProfileIcon.icons[icon.first].first, null, tint = Color.White, modifier = Modifier.size(radius))
        } else {
            val size = (radius.value * if (text.length > 2) 0.6f else 0.78f).sp
            Text(text, color = textColor, fontSize = size, fontWeight = FontWeight.Bold, maxLines = 1)
        }
    }
}
