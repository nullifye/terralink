package my.rfhn.app.terralink.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color

/** Apple system palette, so the Android app matches the macOS client (light & dark). */
@Immutable
data class Palette(
    val bg: Color,
    val card: Color,
    val card2: Color,
    val accent: Color,
    val text: Color,
    val secondary: Color,
    val separator: Color,
    val red: Color,
    val green: Color,
    val orange: Color,
    /** Bluetooth links. */
    val indigo: Color,
    /** LoRa radio links. */
    val amber: Color,
    val dark: Boolean,
)

private val Light = Palette(
    bg = Color(0xFFF2F2F7), card = Color.White, card2 = Color(0xFFE5E5EA),
    accent = Color(0xFF007AFF), text = Color.Black, secondary = Color(0xFF6C6C70),
    separator = Color(0xFFD1D1D6), red = Color(0xFFFF3B30), green = Color(0xFF34C759),
    orange = Color(0xFFFF9500), indigo = Color(0xFF5856D6), amber = Color(0xFFB7860B), dark = false,
)

private val Dark = Palette(
    bg = Color.Black, card = Color(0xFF1C1C1E), card2 = Color(0xFF2C2C2E),
    accent = Color(0xFF0A84FF), text = Color.White, secondary = Color(0xFF98989F),
    separator = Color(0xFF38383A), red = Color(0xFFFF453A), green = Color(0xFF30D158),
    orange = Color(0xFFFF9F0A), indigo = Color(0xFF5E5CE6), amber = Color(0xFFFFCC00), dark = true,
)

private val LocalPalette = staticCompositionLocalOf { Dark }

/** Current palette: `tl.accent`, `tl.secondary`, … */
val tl: Palette
    @Composable @ReadOnlyComposable
    get() = LocalPalette.current

@Composable
fun TerraLinkTheme(content: @Composable () -> Unit) {
    val p = if (isSystemInDarkTheme()) Dark else Light
    val scheme = if (p.dark) {
        darkColorScheme(
            primary = p.accent, onPrimary = Color.White, secondary = p.accent,
            background = p.bg, onBackground = p.text, surface = p.card, onSurface = p.text,
            surfaceVariant = p.card2, onSurfaceVariant = p.secondary, outline = p.separator,
            outlineVariant = p.separator, error = p.red, surfaceContainer = p.card,
            surfaceContainerHigh = p.card, surfaceContainerHighest = p.card2, surfaceContainerLow = p.card,
        )
    } else {
        lightColorScheme(
            primary = p.accent, onPrimary = Color.White, secondary = p.accent,
            background = p.bg, onBackground = p.text, surface = p.card, onSurface = p.text,
            surfaceVariant = p.card2, onSurfaceVariant = p.secondary, outline = p.separator,
            outlineVariant = p.separator, error = p.red, surfaceContainer = p.card,
            surfaceContainerHigh = p.card, surfaceContainerHighest = p.card2, surfaceContainerLow = p.card,
        )
    }
    CompositionLocalProvider(LocalPalette provides p) {
        MaterialTheme(colorScheme = scheme, content = content)
    }
}
