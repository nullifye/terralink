package my.rfhn.app.terralink.ui

import android.app.Activity
import android.content.ClipData
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import androidx.core.content.IntentCompat
import my.rfhn.app.terralink.core.NodeRepository
import my.rfhn.app.terralink.service.Notifications

/**
 * TerraLink in other apps' share menus. Shows nothing: it hands the files or the text to Quick Share in the
 * app's own window, because Android would otherwise open a second one inside the sharing app.
 */
class ShareActivity : Activity() {
    companion object {
        const val EXTRA_FILES = "files"
        const val EXTRA_TEXT = "text"
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val uris = when (intent.action) {
            Intent.ACTION_SEND -> listOfNotNull(IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java))
            Intent.ACTION_SEND_MULTIPLE -> IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
            else -> emptyList()
        }.filterNotNull()
        // Some apps add words to a file; then it's the file that counts.
        val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()
            ?.takeIf { uris.isEmpty() && intent.action == Intent.ACTION_SEND && it.isNotBlank() }
        val open = Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        // Before the first-run setup is done there is no Quick Share screen to show.
        if (NodeRepository.hasIdentity()) {
            if (uris.isNotEmpty()) open.putExtra(Notifications.EXTRA_SHARE, true).putParcelableArrayListExtra(EXTRA_FILES, ArrayList(uris))
            if (text != null) open.putExtra(Notifications.EXTRA_SHARE, true).putExtra(EXTRA_TEXT, text)
        }
        // Passes on the permission to read them, which this activity loses when it ends.
        val withAccess = Intent(open).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        uris.firstOrNull()?.let { first ->
            withAccess.clipData = ClipData.newRawUri(null, first).apply { uris.drop(1).forEach { addItem(ClipData.Item(it)) } }
        }
        runCatching { startActivity(withAccess) }.onFailure { startActivity(open) }
        finish()
    }
}
