package my.rfhn.app.terralink.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.MutableTransitionState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupPositionProvider
import androidx.compose.ui.window.PopupProperties

/** One row of an [IosMenu]. */
data class IosMenuItem(
    val title: String,
    val subtitle: String? = null,
    val icon: ImageVector? = null,
    /** Icon colour; iOS menus use the label colour unless the glyph carries meaning. */
    val iconTint: Color? = null,
    val checked: Boolean = false,
    val destructive: Boolean = false,
    val onClick: () -> Unit,
)

/**
 * iOS-style pull-down menu anchored to its parent (put it in the same Box as the button):
 * rounded translucent card, title left / icon right, hairline separators, leading checkmarks,
 * scale-from-the-button animation. Flips above the button when there is no room below.
 */
@Composable
fun IosMenu(expanded: Boolean, onDismiss: () -> Unit, items: List<IosMenuItem>) {
    val visible = remember { MutableTransitionState(false) }
    visible.targetState = expanded
    if (!visible.currentState && !visible.targetState) return

    val gap = with(LocalDensity.current) { 8.dp.roundToPx() }
    val anyChecked = items.any { it.checked }
    Popup(
        popupPositionProvider = remember(gap) { MenuPosition(gap) },
        onDismissRequest = onDismiss,
        properties = PopupProperties(focusable = true),
    ) {
        AnimatedVisibility(
            visibleState = visible,
            enter = scaleIn(tween(160), initialScale = 0.6f, transformOrigin = TransformOrigin(1f, 0f)) + fadeIn(tween(120)),
            exit = scaleOut(tween(120), targetScale = 0.8f, transformOrigin = TransformOrigin(1f, 0f)) + fadeOut(tween(120)),
        ) {
            val shape = RoundedCornerShape(14.dp)
            Column(
                Modifier
                    .padding(6.dp) // room for the shadow
                    .width(250.dp)
                    .shadow(24.dp, shape, ambientColor = Color.Black.copy(alpha = 0.35f), spotColor = Color.Black.copy(alpha = 0.35f))
                    .clip(shape)
                    .background(if (tl.dark) Color(0xFF2C2C2E) else Color(0xFFFCFCFD)),
            ) {
                items.forEachIndexed { i, item ->
                    if (i > 0) Box(Modifier.fillMaxWidth().height(0.5.dp).background(tl.separator))
                    MenuRow(item, leadingSpace = anyChecked) { onDismiss(); item.onClick() }
                }
            }
        }
    }
}

@Composable
private fun MenuRow(item: IosMenuItem, leadingSpace: Boolean, onClick: () -> Unit) {
    val color = if (item.destructive) tl.red else tl.text
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 11.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (leadingSpace) {
            Box(Modifier.width(26.dp)) {
                if (item.checked) Icon(Icons.Filled.Check, "Selected", tint = color, modifier = Modifier.size(18.dp))
            }
        }
        Column(Modifier.weight(1f)) {
            Text(item.title, color = color, fontSize = 17.sp)
            item.subtitle?.let { Text(it, color = tl.secondary, fontSize = 13.sp) }
        }
        item.icon?.let {
            Spacer(Modifier.width(12.dp))
            Icon(it, null, tint = item.iconTint ?: color, modifier = Modifier.size(22.dp))
        }
    }
}

/** Right-aligns the menu with its anchor, below it when it fits, otherwise above; clamps to the window. */
private class MenuPosition(private val gap: Int) : PopupPositionProvider {
    override fun calculatePosition(
        anchorBounds: IntRect,
        windowSize: IntSize,
        layoutDirection: LayoutDirection,
        popupContentSize: IntSize,
    ): IntOffset {
        val maxX = (windowSize.width - popupContentSize.width).coerceAtLeast(0)
        val x = (anchorBounds.right - popupContentSize.width).coerceIn(0, maxX)
        val below = anchorBounds.bottom - gap / 2
        val y = if (below + popupContentSize.height <= windowSize.height - gap) below
        else (anchorBounds.top - popupContentSize.height + gap / 2).coerceAtLeast(0)
        return IntOffset(x, y)
    }
}
