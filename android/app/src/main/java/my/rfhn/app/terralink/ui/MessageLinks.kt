package my.rfhn.app.terralink.ui

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.text.SpannableString
import android.text.style.URLSpan
import android.text.util.Linkify
import android.widget.Toast
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextDecoration

/** A link found in a message: web address, email address or phone number. */
data class MessageLink(val kind: Kind, val value: String, val uri: String) {
    enum class Kind(val copyLabel: String) { Web("Copy Link"), Email("Copy Email"), Phone("Copy Phone Number") }
}

data class LinkedText(val text: AnnotatedString, val links: List<MessageLink>)

private val allowedSchemes = setOf("http", "https", "mailto", "tel")

/**
 * Finds web links, email addresses and phone numbers with the platform's [Linkify] and turns them into
 * tappable, underlined spans. Taps go through [onOpen] so a missing handler can't crash the app.
 */
fun linkify(text: String, linkColor: Color, onOpen: (String) -> Unit): LinkedText {
    val spannable = SpannableString(text)
    if (!Linkify.addLinks(spannable, Linkify.WEB_URLS or Linkify.EMAIL_ADDRESSES or Linkify.PHONE_NUMBERS)) {
        return LinkedText(AnnotatedString(text), emptyList())
    }
    val styles = TextLinkStyles(
        style = SpanStyle(color = linkColor, textDecoration = TextDecoration.Underline),
        pressedStyle = SpanStyle(color = linkColor, background = linkColor.copy(alpha = 0.18f), textDecoration = TextDecoration.Underline),
    )
    val spans = spannable.getSpans(0, spannable.length, URLSpan::class.java)
        .sortedBy { spannable.getSpanStart(it) }
    val links = mutableListOf<MessageLink>()
    val annotated = buildAnnotatedString {
        append(text)
        for (span in spans) {
            val uri = span.url
            val scheme = Uri.parse(uri).scheme?.lowercase() ?: continue
            if (scheme !in allowedSchemes) continue
            // Real phone numbers have 7+ digits; this skips ports and short codes like "45001".
            if (scheme == "tel" && uri.count { it.isDigit() } < 7) continue
            val start = spannable.getSpanStart(span)
            val end = spannable.getSpanEnd(span)
            addLink(LinkAnnotation.Url(uri, styles) { onOpen(uri) }, start, end)
            val kind = when (scheme) {
                "mailto" -> MessageLink.Kind.Email
                "tel" -> MessageLink.Kind.Phone
                else -> MessageLink.Kind.Web
            }
            links += MessageLink(kind, text.substring(start, end), uri)
        }
    }
    return LinkedText(annotated, links)
}

/** Opens a message link in the matching app (browser, mail, dialer). */
fun openLink(ctx: Context, uri: String) {
    val action = if (uri.startsWith("tel:", ignoreCase = true)) Intent.ACTION_DIAL else Intent.ACTION_VIEW
    try {
        ctx.startActivity(Intent(action, Uri.parse(uri)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    } catch (_: ActivityNotFoundException) {
        Toast.makeText(ctx, "No app can open this link", Toast.LENGTH_SHORT).show()
    }
}
