package my.rfhn.app.terralink.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathBuilder
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.unit.dp
import kotlin.math.floor
import kotlin.math.hypot

/**
 * Mesh icon: three ring nodes joined by dotted links, the Android counterpart of the Mac app's
 * mesh symbol (used for the map and for peers reached through relays). Single colour, so
 * `Icon(tint = …)` colours it.
 */
val MeshIcon: ImageVector by lazy {
    val nodes = listOf(5f to 6f, 19f to 6f, 12f to 18.5f)
    val nodeR = 2.6f
    val dotR = 0.95f
    ImageVector.Builder("Mesh", 24.dp, 24.dp, 24f, 24f).apply {
        path(stroke = SolidColor(Color.Black), strokeLineWidth = 1.7f) {
            for ((x, y) in nodes) circle(x, y, nodeR)
        }
        path(fill = SolidColor(Color.Black)) {
            // Dots along all three sides, clear of the nodes at both ends.
            for ((a, b) in nodes.zip(nodes.drop(1) + nodes.first())) {
                val d = hypot(b.first - a.first, b.second - a.second)
                val from = nodeR + 2f
                val to = d - nodeR - 2f
                val count = floor((to - from) / 2.2f).toInt() + 1
                val step = if (count > 1) (to - from) / (count - 1) else 0f
                for (i in 0 until count) {
                    val t = (from + i * step) / d
                    circle(a.first + (b.first - a.first) * t, a.second + (b.second - a.second) * t, dotR)
                }
            }
        }
    }.build()
}

private fun PathBuilder.circle(cx: Float, cy: Float, r: Float) {
    moveTo(cx - r, cy)
    arcToRelative(r, r, 0f, isMoreThanHalf = true, isPositiveArc = true, dx1 = 2 * r, dy1 = 0f)
    arcToRelative(r, r, 0f, isMoreThanHalf = true, isPositiveArc = true, dx1 = -2 * r, dy1 = 0f)
    close()
}
