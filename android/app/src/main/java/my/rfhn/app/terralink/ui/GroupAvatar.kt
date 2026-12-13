package my.rfhn.app.terralink.ui

import androidx.compose.foundation.Canvas
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.graphicsLayer
import kotlin.math.min

/**
 * A group's avatar, the same as the Mac's: a filled circle with three people cut out of it, the
 * one in front shaped like a contact avatar's person and the two behind it the same at 65 %.
 * Their bodies stop at a rim inside the circle. The circle takes 20/24 of the box, like
 * Material's AccountCircle, so it sits at the same size as a 1:1 chat's avatar. The people are
 * cut out, so they show whatever is behind the avatar.
 */
@Composable
fun GroupAvatar(color: Color, modifier: Modifier = Modifier) {
    Canvas(modifier.graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen)) {
        val d = min(size.width, size.height) * (20f / 24f)
        val o = Offset((size.width - d) / 2, (size.height - d) / 2)
        // An oval by centre and radii, in fractions of the circle's diameter.
        fun oval(cx: Float, cy: Float, rx: Float, ry: Float) =
            Rect(o.x + (cx - rx) * d, o.y + (cy - ry) * d, o.x + (cx + rx) * d, o.y + (cy + ry) * d)
        // A head (centre y, radii) over a body (top, half-width, height); `g` widens it all for
        // the rim that parts the front person from those behind.
        fun person(cx: Float, headY: Float, headRx: Float, headRy: Float, bodyTop: Float, bodyRx: Float, bodyRy: Float, g: Float = 0f) =
            Path().apply {
                addOval(oval(cx, headY, headRx + g, headRy + g))
                addOval(oval(cx, bodyTop + bodyRy, bodyRx + g, bodyRy + g))
            }

        drawOval(color, topLeft = o, size = Size(d, d))
        clipPath(Path().apply { addOval(oval(0.5f, 0.5f, 0.426f, 0.426f)) }) {
            val k = 0.65f
            for (x in listOf(0.21f, 0.79f)) {
                drawPath(person(x, 0.37f, 0.168f * k, 0.183f * k, 0.37f + 0.266f * k, 0.32f * k, 0.2f * k), Color.Black, blendMode = BlendMode.Clear)
            }
            // 7.2 % of the circle: about as wide as the rim at the bottom.
            drawPath(person(0.5f, 0.401f, 0.168f, 0.183f, 0.667f, 0.32f, 0.2f, g = 0.072f), color)
            drawPath(person(0.5f, 0.401f, 0.168f, 0.183f, 0.667f, 0.32f, 0.2f), Color.Black, blendMode = BlendMode.Clear)
        }
    }
}

/**
 * The group avatar's three people as one solid figure, for inside a tinted circle (the call
 * screen), as the phone icon is for a 1:1 call. Same shapes and gap as [GroupAvatar]; the bases
 * are rounded by the same inner circle. Placed as in the avatar: give it the circle's box and it
 * sits in that circle exactly where the avatar's people sit in theirs.
 */
@Composable
fun GroupFigure(color: Color, modifier: Modifier = Modifier) {
    Canvas(modifier.graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen)) {
        val d = min(size.width, size.height)
        val o = Offset((size.width - d) / 2, (size.height - d) / 2)
        fun oval(cx: Float, cy: Float, rx: Float, ry: Float) =
            Rect(o.x + (cx - rx) * d, o.y + (cy - ry) * d, o.x + (cx + rx) * d, o.y + (cy + ry) * d)
        fun person(cx: Float, headY: Float, headRx: Float, headRy: Float, bodyTop: Float, bodyRx: Float, bodyRy: Float, g: Float = 0f) =
            Path().apply {
                addOval(oval(cx, headY, headRx + g, headRy + g))
                addOval(oval(cx, bodyTop + bodyRy, bodyRx + g, bodyRy + g))
            }
        clipPath(Path().apply { addOval(oval(0.5f, 0.5f, 0.426f, 0.426f)) }) {
            val k = 0.65f
            for (x in listOf(0.21f, 0.79f)) {
                drawPath(person(x, 0.37f, 0.168f * k, 0.183f * k, 0.37f + 0.266f * k, 0.32f * k, 0.2f * k), color)
            }
            drawPath(person(0.5f, 0.401f, 0.168f, 0.183f, 0.667f, 0.32f, 0.2f, g = 0.072f), Color.Black, blendMode = BlendMode.Clear)
            drawPath(person(0.5f, 0.401f, 0.168f, 0.183f, 0.667f, 0.32f, 0.2f), color)
        }
    }
}

/**
 * One person as a solid figure, for inside a tinted circle (a 1:1 call screen): placed in the
 * box's circle as the people of [GroupFigure] are, so 1:1 and group calls match.
 */
@Composable
fun PersonFigure(color: Color, modifier: Modifier = Modifier) {
    Canvas(modifier) {
        val d = min(size.width, size.height)
        val o = Offset((size.width - d) / 2, (size.height - d) / 2)
        fun oval(cx: Float, cy: Float, rx: Float, ry: Float) =
            Rect(o.x + (cx - rx) * d, o.y + (cy - ry) * d, o.x + (cx + rx) * d, o.y + (cy + ry) * d)
        clipPath(Path().apply { addOval(oval(0.5f, 0.5f, 0.426f, 0.426f)) }) {
            drawPath(
                Path().apply {
                    addOval(oval(0.5f, 0.401f, 0.168f, 0.183f))
                    addOval(oval(0.5f, 0.867f, 0.32f, 0.2f))
                },
                color,
            )
        }
    }
}
