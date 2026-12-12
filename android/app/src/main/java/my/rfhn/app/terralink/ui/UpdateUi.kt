package my.rfhn.app.terralink.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.SystemUpdate
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import my.rfhn.app.terralink.core.Updater
import my.rfhn.app.terralink.core.Updater.State

/** One-line description of the updater state, shared by the banner and Settings. */
private fun statusText(s: State): String = when (s) {
    State.Idle -> "Tap Check to look for a newer version"
    State.Checking -> "Checking…"
    is State.UpToDate -> "You're up to date"
    is State.Available -> "Version ${s.release.version} is available"
    is State.Downloading -> "Downloading ${s.release.version}… ${(s.progress * 100).toInt()}%"
    is State.Ready -> "Version ${s.release.version} is ready to install"
    is State.Failed -> s.message
}

@Composable
private fun ActionText(label: String, onClick: () -> Unit) {
    Text(
        label, color = tl.accent, fontSize = 15.sp, fontWeight = FontWeight.SemiBold,
        modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable(onClick = onClick).padding(horizontal = 8.dp, vertical = 6.dp),
    )
}

/** The primary action for the current state (Check / Download / Install / Retry), or a spinner. */
@Composable
private fun UpdateAction(s: State) {
    val ctx = LocalContext.current
    when (s) {
        State.Checking -> CircularProgressIndicator(Modifier.size(20.dp), color = tl.accent, strokeWidth = 2.dp)
        is State.Downloading -> Text("${(s.progress * 100).toInt()}%", color = tl.secondary, fontSize = 14.sp)
        is State.Available -> ActionText("Download") { Updater.download() }
        is State.Ready -> ActionText("Install") { Updater.install(ctx) }
        is State.Failed -> if (s.release != null) ActionText("Retry") { Updater.download() } else ActionText("Check") { Updater.check() }
        else -> ActionText("Check") { Updater.check() }
    }
}

/** Home-screen card shown while a newer version is available, downloading or ready. */
@Composable
fun UpdateBanner() {
    val s by Updater.state.collectAsStateWithLifecycle()
    val dismissed by Updater.dismissed.collectAsStateWithLifecycle()
    val release = when (s) {
        is State.Available -> (s as State.Available).release.takeIf { it.version != dismissed }
        is State.Downloading -> (s as State.Downloading).release
        is State.Ready -> (s as State.Ready).release
        is State.Failed -> (s as State.Failed).release
        else -> null
    } ?: return
    Column(
        Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp).fillMaxWidth()
            .clip(RoundedCornerShape(12.dp)).background(tl.accent.copy(alpha = 0.12f))
            .padding(start = 14.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Filled.SystemUpdate, null, tint = tl.accent, modifier = Modifier.size(22.dp))
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text("TerraLink ${release.version}", color = tl.text, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
                Text(statusText(s), color = tl.secondary, fontSize = 13.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            UpdateAction(s)
            if (s is State.Available) {
                IconButton(onClick = { Updater.dismiss(release.version) }) {
                    Icon(Icons.Filled.Close, "Not now", tint = tl.secondary, modifier = Modifier.size(18.dp))
                }
            }
        }
        val st = s
        if (st is State.Downloading) {
            LinearProgressIndicator(
                progress = { st.progress },
                modifier = Modifier.fillMaxWidth().padding(top = 8.dp, end = 10.dp),
                color = tl.accent, trackColor = tl.separator,
            )
        }
    }
}

/** "UPDATES" section for Settings. */
@Composable
fun UpdatesSection() {
    val s by Updater.state.collectAsStateWithLifecycle()
    val auto by Updater.autoCheck.collectAsStateWithLifecycle()
    val ctx = LocalContext.current
    SectionHeader("Updates")
    GroupCard {
        ListRow(
            icon = Icons.Filled.SystemUpdate, tint = tl.accent,
            title = "TerraLink ${Updater.currentVersion}",
            subtitle = statusText(s),
        ) { UpdateAction(s) }
        val st = s
        if (st is State.Downloading) {
            LinearProgressIndicator(
                progress = { st.progress },
                modifier = Modifier.fillMaxWidth().padding(start = 62.dp, end = 16.dp, bottom = 10.dp),
                color = tl.accent, trackColor = tl.separator,
            )
        }
        if (st is State.Ready && !Updater.canInstallPackages(ctx)) {
            Text(
                "Android will ask you to allow TerraLink to install apps. Allow it, come back, and tap Install again.",
                color = tl.secondary, fontSize = 12.sp, modifier = Modifier.padding(start = 62.dp, end = 16.dp, bottom = 10.dp),
            )
        }
        val notes = when (st) {
            is State.Available -> st.release.notes
            is State.Ready -> st.release.notes
            else -> ""
        }
        if (notes.isNotBlank()) {
            val accent = tl.accent
            val rendered = remember(notes, accent) { Markdown.render(notes, accent) { openLink(ctx, it) } }
            Text(
                rendered, color = tl.secondary, fontSize = 13.sp,
                maxLines = 12, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(start = 62.dp, end = 16.dp, bottom = 10.dp),
            )
        }
        RowDivider()
        Row(
            Modifier.fillMaxWidth().padding(start = 62.dp, end = 12.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text("Check automatically", color = tl.text, fontSize = 16.sp, modifier = Modifier.weight(1f))
            Switch(
                checked = auto,
                onCheckedChange = { Updater.setAutoCheck(it) },
                colors = SwitchDefaults.colors(checkedTrackColor = tl.green),
            )
        }
    }
    SectionFooter(
        "Updates come from github.com/${Updater.REPO} releases and need an internet connection. " +
            "Checking sends GitHub a plain request; nothing about you or your peers. " +
            "Android only installs an update signed with the same key as this app.",
    )
}
