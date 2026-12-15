package my.rfhn.app.terralink.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Share
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import my.rfhn.app.terralink.core.BackgroundHealth
import my.rfhn.app.terralink.core.ServiceLog
import uniffi.terralink_core.NodeDiagnostics
import uniffi.terralink_core.PeerDiagnostics

/**
 * Every peer's route, recently lost peers and why, and link trouble: for answering "why can't
 * X see Y". Refreshes every 2 s; the report can be shared or copied as text.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DiagnosticsScreen(onBack: () -> Unit) {
    val context = LocalContext.current
    var diag by remember { mutableStateOf<NodeDiagnostics?>(null) }
    var background by remember { mutableStateOf<BackgroundFacts?>(null) }
    LaunchedEffect(Unit) {
        while (isActive) {
            diag = withContext(Dispatchers.Default) { runCatching { uniffi.terralink_core.getDiagnostics() }.getOrNull() }
            background = withContext(Dispatchers.IO) {
                BackgroundFacts(ServiceLog.runningText(), ServiceLog.exits(context, 3), ServiceLog.entries(8), ServiceLog.report(context))
            }
            delay(2_000)
        }
    }
    Scaffold(
        containerColor = tl.bg,
        contentWindowInsets = WindowInsets(0),
        topBar = {
            TopAppBar(
                windowInsets = WindowInsets(0),
                colors = TopAppBarDefaults.topAppBarColors(containerColor = tl.bg),
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back", tint = tl.accent) }
                },
                title = { Text("Diagnostics", fontWeight = FontWeight.SemiBold, color = tl.text) },
                actions = {
                    val report = background?.let { b -> listOfNotNull(diag?.report, b.report).joinToString("\n\n") }
                    IconButton(onClick = { report?.let { copy(context, it) } }, enabled = report != null) {
                        Icon(Icons.Filled.ContentCopy, "Copy report", tint = tl.accent)
                    }
                    IconButton(onClick = { report?.let { share(context, it) } }, enabled = report != null) {
                        Icon(Icons.Filled.Share, "Share report", tint = tl.accent)
                    }
                },
            )
        },
    ) { pad ->
        val d = diag
        Column(Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState())) {
            background?.let { BackgroundSection(it) }
            if (d == null) {
                SectionFooter("Start the radio to see diagnostics.")
                return@Column
            }
            SectionHeader("This device")
            GroupCard {
                Fact("Network", d.networkMode.ifBlank { "Unknown" })
                RowDivider(16.dp)
                Fact("Beacons", "every ${d.beaconIntervalSecs} s" + if (d.fastBeacons) " (fast for now)" else "")
                RowDivider(16.dp)
                Fact("Bluetooth links", "${d.bluetoothLinks}")
            }
            val present = d.peers.filter { it.present }
            val gone = d.peers.filter { !it.present }
            SectionHeader("Nearby (${present.size})")
            GroupCard {
                if (present.isEmpty()) Fact("Peers", "None right now")
                present.forEachIndexed { i, p ->
                    if (i > 0) RowDivider(16.dp)
                    PeerDiagnosticsRow(p)
                }
            }
            if (gone.isNotEmpty()) {
                SectionHeader("Recently lost")
                GroupCard {
                    gone.forEachIndexed { i, p ->
                        if (i > 0) RowDivider(16.dp)
                        PeerDiagnosticsRow(p)
                    }
                }
            }
            SectionFooter("Counts are since the radio started. Share the report when a device can't see another.")
            Spacer(Modifier.height(24.dp))
        }
    }
}

private class BackgroundFacts(
    val running: String,
    val exits: List<Pair<Long, String>>,
    val events: List<ServiceLog.Entry>,
    val report: String,
)

/** Whether the service stayed alive and awake; shown with the radio off too. */
@Composable
private fun BackgroundSection(b: BackgroundFacts) {
    val unrestricted by BackgroundHealth.unrestricted.collectAsStateWithLifecycle()
    SectionHeader("Background")
    GroupCard {
        Fact("Running", b.running)
        RowDivider(16.dp)
        Fact("Battery", if (unrestricted) "Not restricted" else "Restricted: Android may pause TerraLink")
        b.exits.forEach { (at, why) ->
            RowDivider(16.dp)
            Fact("Process ended", "${ServiceLog.time(at)}\n$why")
        }
    }
    if (b.events.isNotEmpty()) {
        SectionHeader("Service events")
        GroupCard {
            b.events.forEachIndexed { i, e ->
                if (i > 0) RowDivider(16.dp)
                Fact(ServiceLog.time(e.at), e.text)
            }
        }
    }
}

@Composable
private fun Fact(label: String, value: String) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(label, color = tl.secondary, fontSize = 15.sp, modifier = Modifier.width(130.dp))
        Text(value, color = tl.text, fontSize = 15.sp)
    }
}

@Composable
private fun PeerDiagnosticsRow(p: PeerDiagnostics) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp)) {
        SignalBars(p.signalBars.toInt(), Modifier.padding(top = 4.dp))
        Spacer(Modifier.width(12.dp))
        SelectionContainer {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(p.displayName, color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.Medium)
                    Spacer(Modifier.width(6.dp))
                    Text(p.peerId.take(8), color = tl.secondary, fontSize = 12.sp, fontFamily = FontFamily.Monospace)
                }
                if (p.present) {
                    Text(p.route, color = tl.text, fontSize = 14.sp)
                    Text(heard(p), color = tl.secondary, fontSize = 13.sp)
                    val trouble = p.queuedMessages > 0u || p.connectFailures > 0u || p.refused > 0u || p.bluetoothDrops > 0u
                    Text(
                        "queued ${p.queuedMessages} · link restarts ${p.linkRestarts} · failed connects ${p.connectFailures}" +
                            " · refused ${p.refused} · Bluetooth drops ${p.bluetoothDrops}",
                        color = if (trouble) tl.orange else tl.secondary,
                        fontSize = 13.sp,
                    )
                } else {
                    Text("Lost ${ago(p.heardSecsAgo)}: ${p.note}", color = tl.text, fontSize = 14.sp)
                    if (p.queuedMessages > 0u) {
                        Text("${p.queuedMessages} messages waiting for it", color = tl.orange, fontSize = 13.sp)
                    }
                }
            }
        }
    }
}

private fun heard(p: PeerDiagnostics): String = buildList {
    add("heard ${ago(p.heardSecsAgo)}")
    p.ipHeardSecsAgo?.let { add("IP ${ago(it)}") }
    p.loraHeardSecsAgo?.let { add("LoRa ${ago(it)}") }
    p.rttMs?.let { add("round trip ${Math.round(it)} ms") }
    if (p.rssiDbm > -127) add("${p.rssiDbm} dBm")
}.joinToString(" · ")

private fun ago(s: UInt): String = when {
    s < 60u -> "$s s ago"
    s < 3600u -> "${s / 60u} min ago"
    else -> "${s / 3600u} h ago"
}

private fun copy(context: Context, text: String) {
    val cm = context.getSystemService(ClipboardManager::class.java) ?: return
    cm.setPrimaryClip(ClipData.newPlainText("TerraLink diagnostics", text))
}

private fun share(context: Context, text: String) {
    val send = Intent(Intent.ACTION_SEND).apply {
        type = "text/plain"
        putExtra(Intent.EXTRA_SUBJECT, "TerraLink diagnostics")
        putExtra(Intent.EXTRA_TEXT, text)
    }
    context.startActivity(Intent.createChooser(send, "Share diagnostics"))
}
