package my.rfhn.app.terralink.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AccountCircle
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.CellTower
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.DirectionsCar
import androidx.compose.material.icons.filled.Eco
import androidx.compose.material.icons.filled.Favorite
import androidx.compose.material.icons.filled.Festival
import androidx.compose.material.icons.filled.Flight
import androidx.compose.material.icons.filled.Home
import androidx.compose.material.icons.filled.Landscape
import androidx.compose.material.icons.filled.LocalFireDepartment
import androidx.compose.material.icons.filled.MedicalServices
import androidx.compose.material.icons.filled.PedalBike
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.Sailing
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material.icons.filled.Star
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import my.rfhn.app.terralink.core.NodeRepository

/**
 * Profile icons (0.8.0): the value shared over the mesh is 1 + icon * 16 + colour, with icon 0–15
 * and colour 0–9; 0 means none (each app keeps its default look). The tables are in the same order
 * on every platform.
 */
object ProfileIcon {
    /** person, star, heart, bolt, leaf, flame, mountain, tent, bicycle, car, boat, plane, medical, shield, antenna, house. */
    val icons: List<Pair<ImageVector, String>> = listOf(
        Icons.Filled.Person to "Person",
        Icons.Filled.Star to "Star",
        Icons.Filled.Favorite to "Heart",
        Icons.Filled.Bolt to "Bolt",
        Icons.Filled.Eco to "Leaf",
        Icons.Filled.LocalFireDepartment to "Flame",
        Icons.Filled.Landscape to "Mountain",
        Icons.Filled.Festival to "Tent",
        Icons.Filled.PedalBike to "Bicycle",
        Icons.Filled.DirectionsCar to "Car",
        Icons.Filled.Sailing to "Boat",
        Icons.Filled.Flight to "Plane",
        Icons.Filled.MedicalServices to "Medical",
        Icons.Filled.Shield to "Shield",
        Icons.Filled.CellTower to "Antenna",
        Icons.Filled.Home to "House",
    )

    /** blue, teal, green, yellow, orange, red, pink, purple, brown, grey. */
    val colors: List<Pair<Color, String>> = listOf(
        Color(0xFF0A84FF) to "Blue",
        Color(0xFF30B0C7) to "Teal",
        Color(0xFF34C759) to "Green",
        Color(0xFFFFCC00) to "Yellow",
        Color(0xFFFF9500) to "Orange",
        Color(0xFFFF3B30) to "Red",
        Color(0xFFFF2D55) to "Pink",
        Color(0xFFAF52DE) to "Purple",
        Color(0xFFA2845E) to "Brown",
        Color(0xFF8E8E93) to "Grey",
    )

    fun value(icon: Int, color: Int): UShort = (1 + icon * 16 + color).toUShort()

    /** (icon, colour) indexes, or null for 0 and values outside the tables. */
    fun decode(avatar: UShort): Pair<Int, Int>? {
        val v = avatar.toInt() - 1
        if (v < 0) return null
        val icon = v / 16
        val color = v % 16
        return if (icon in icons.indices && color in colors.indices) icon to color else null
    }
}

/**
 * A profile icon: a white glyph on a colour circle. [fraction] is how much of the box the circle
 * fills (20/24 matches Material's AccountCircle). Without an icon, [fallback] draws the usual look.
 */
@Composable
fun ProfileAvatar(
    avatar: UShort,
    size: Dp,
    modifier: Modifier = Modifier,
    fraction: Float = 1f,
    fallback: @Composable () -> Unit = {
        Icon(Icons.Filled.AccountCircle, null, tint = tl.accent, modifier = modifier.size(size))
    },
) {
    val (icon, color) = ProfileIcon.decode(avatar) ?: return fallback()
    Box(modifier.size(size), contentAlignment = Alignment.Center) {
        val d = size * fraction
        Box(
            Modifier.size(d).clip(CircleShape).background(ProfileIcon.colors[color].first)
                .semantics { contentDescription = ProfileIcon.icons[icon].second },
            contentAlignment = Alignment.Center,
        ) {
            Icon(ProfileIcon.icons[icon].first, null, tint = Color.White, modifier = Modifier.size(d * 0.56f))
        }
    }
}

/** Settings' profile icon picker: 16 icons, 10 colours, and None. Changes apply at once. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ProfileIconSheet(onDismiss: () -> Unit) {
    val avatar by NodeRepository.avatar.collectAsStateWithLifecycle()
    val name by NodeRepository.displayName.collectAsStateWithLifecycle()
    val current = ProfileIcon.decode(avatar)
    val icon = current?.first ?: 0
    val color = current?.second ?: 0
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = tl.bg,
    ) {
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 24.dp)) {
            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                Text("Profile Icon", color = tl.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
                Spacer(Modifier.height(14.dp))
                ProfileAvatar(avatar, 72.dp) { InitialAvatar(name, 72.dp) }
                Spacer(Modifier.height(4.dp))
            }

            SectionHeader("Icon")
            GroupCard {
                Column(Modifier.fillMaxWidth().padding(12.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    ProfileIcon.icons.indices.chunked(4).forEach { row ->
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                            row.forEach { i ->
                                val selected = current != null && i == icon
                                val tint = ProfileIcon.colors[color].first
                                Box(
                                    Modifier.size(52.dp).clip(CircleShape)
                                        .background(if (selected) tint else tint.copy(alpha = 0.16f))
                                        .clickable(onClickLabel = ProfileIcon.icons[i].second) { NodeRepository.setAvatar(ProfileIcon.value(i, color)) }
                                        .semantics { contentDescription = ProfileIcon.icons[i].second },
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Icon(
                                        ProfileIcon.icons[i].first, null,
                                        tint = if (selected) Color.White else tint, modifier = Modifier.size(28.dp),
                                    )
                                }
                            }
                        }
                    }
                }
            }

            SectionHeader("Colour")
            GroupCard {
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 14.dp),
                    horizontalArrangement = Arrangement.SpaceEvenly,
                ) {
                    ProfileIcon.colors.forEachIndexed { i, (c, label) ->
                        val selected = current != null && i == color
                        Box(
                            Modifier.size(28.dp).clip(CircleShape).background(c)
                                .then(if (selected) Modifier.border(2.dp, tl.text.copy(alpha = 0.7f), CircleShape) else Modifier)
                                .clickable(onClickLabel = label) { NodeRepository.setAvatar(ProfileIcon.value(icon, i)) }
                                .semantics { contentDescription = label },
                            contentAlignment = Alignment.Center,
                        ) {
                            if (selected) Icon(Icons.Filled.Check, null, tint = Color.White, modifier = Modifier.size(16.dp))
                        }
                    }
                }
            }

            Spacer(Modifier.height(22.dp))
            GroupCard {
                Text(
                    "None", color = if (current == null) tl.secondary else tl.red, fontSize = 16.sp,
                    modifier = Modifier.fillMaxWidth()
                        .clickable(enabled = current != null) { NodeRepository.setAvatar(0u) }
                        .padding(16.dp),
                )
            }
            SectionFooter("Nearby devices on TerraLink 0.8.0 or later see your icon next to your name.")
        }
    }
}

/** This device's look without a profile icon: its initial on an accent circle. */
@Composable
fun InitialAvatar(name: String, size: Dp) {
    Box(Modifier.size(size).clip(CircleShape).background(tl.accent), contentAlignment = Alignment.Center) {
        Text(
            name.trim().take(1).uppercase().ifEmpty { "?" },
            color = Color.White, fontSize = (size.value * 0.45f).sp, fontWeight = FontWeight.SemiBold,
        )
    }
}

/** A peer row's tile: the profile icon with a small route badge, or [fallback] without an icon. */
@Composable
fun PeerTile(avatar: UShort, badge: ImageVector, badgeTint: Color, fallback: @Composable () -> Unit) {
    if (ProfileIcon.decode(avatar) == null) return fallback()
    Box(Modifier.size(34.dp)) {
        ProfileAvatar(avatar, 34.dp)
        Box(
            Modifier.align(Alignment.BottomEnd).size(15.dp).clip(RoundedCornerShape(50)).background(tl.card).padding(1.5.dp)
                .clip(CircleShape).background(badgeTint),
            contentAlignment = Alignment.Center,
        ) {
            Icon(badge, null, tint = Color.White, modifier = Modifier.size(9.dp))
        }
    }
}
