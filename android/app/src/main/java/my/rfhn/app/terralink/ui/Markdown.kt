package my.rfhn.app.terralink.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle

/**
 * Minimal Markdown for release notes, no library needed:
 * - `# Heading` lines in bold; `- item` / `* item` bullets as "•";
 * - inline `**bold**`, `__bold__`, `*italic*`, `` `code` ``, `[text](https://…)`;
 * - bare http(s) URLs become links.
 * Anything else is shown as written.
 */
object Markdown {
    // Order matters: links and code first, then bold before italic.
    private val inline = Regex(
        """\[([^\]\n]+)]\((https?://[^)\s]+)\)""" + // 1 text, 2 url
            """|`([^`\n]+)`""" + // 3 code
            """|\*\*([^*\n]+?)\*\*|__([^_\n]+?)__""" + // 4, 5 bold
            """|(?<![\w*])\*(?![\s*])([^*\n]+?)(?<!\s)\*(?![\w*])""" + // 6 italic
            """|(https?://[^\s<>()\[\]]+[^\s<>()\[\].,;:!?'"])""", // 7 bare URL
    )
    private val heading = Regex("""^\s{0,3}#{1,6}\s+(.*)$""")
    private val bullet = Regex("""^(\s*)[-*+]\s+(.*)$""")

    fun render(text: String, linkColor: Color, onOpen: (String) -> Unit): AnnotatedString {
        val linkStyles = TextLinkStyles(
            style = SpanStyle(color = linkColor, textDecoration = TextDecoration.Underline),
            pressedStyle = SpanStyle(color = linkColor, background = linkColor.copy(alpha = 0.18f)),
        )
        return buildAnnotatedString {
            text.trim().lines().forEachIndexed { i, raw ->
                if (i > 0) append('\n')
                val h = heading.find(raw)
                val b = if (h == null) bullet.find(raw) else null
                when {
                    h != null -> withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) {
                        appendInline(h.groupValues[1], linkStyles, onOpen)
                    }
                    b != null -> {
                        append(b.groupValues[1])
                        append("• ")
                        appendInline(b.groupValues[2], linkStyles, onOpen)
                    }
                    else -> appendInline(raw, linkStyles, onOpen)
                }
            }
        }
    }

    private fun AnnotatedString.Builder.appendInline(line: String, links: TextLinkStyles, onOpen: (String) -> Unit) {
        var at = 0
        for (m in inline.findAll(line)) {
            append(line.substring(at, m.range.first))
            val g = m.groups
            when {
                g[1] != null -> link(g[1]!!.value, g[2]!!.value, links, onOpen)
                g[3] != null -> withStyle(SpanStyle(fontFamily = FontFamily.Monospace, background = Color(0x1F888888))) {
                    append(g[3]!!.value)
                }
                g[4] != null || g[5] != null -> withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) {
                    appendInline((g[4] ?: g[5])!!.value, links, onOpen)
                }
                g[6] != null -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
                    appendInline(g[6]!!.value, links, onOpen)
                }
                g[7] != null -> link(g[7]!!.value, g[7]!!.value, links, onOpen)
            }
            at = m.range.last + 1
        }
        append(line.substring(at))
    }

    private fun AnnotatedString.Builder.link(label: String, url: String, styles: TextLinkStyles, onOpen: (String) -> Unit) {
        withLink(LinkAnnotation.Url(url, styles) { onOpen(url) }) { append(label) }
    }
}
