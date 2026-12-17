package my.rfhn.app.terralink.ui

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.text.format.DateUtils
import android.text.format.Formatter
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.HelpOutline
import androidx.compose.material.icons.automirrored.filled.InsertDriveFile
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Cancel
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.Laptop
import androidx.compose.material.icons.filled.Smartphone
import androidx.compose.material.icons.filled.Tablet
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material.icons.outlined.FolderOpen
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import my.rfhn.app.terralink.quickshare.QuickShareFiles
import my.rfhn.app.terralink.quickshare.QuickShareModel
import my.rfhn.app.terralink.quickshare.ShareRecord
import my.rfhn.app.terralink.quickshare.ShareState
import my.rfhn.app.terralink.quickshare.ShareStep
import my.rfhn.app.terralink.quickshare.ShareTransfer
import my.rfhn.app.terralink.quickshare.fileCount
import uniffi.terralink_core.QuickShareKind

/** Quick Share: the same parts, in the same order and words, as in the Mac and Windows apps. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun QuickShareScreen(onBack: () -> Unit) {
    val s by QuickShareModel.state.collectAsStateWithLifecycle()
    s.problem?.let { text ->
        IosAlert("Quick Share", text, onDismiss = QuickShareModel::problemSeen, actions = listOf(AlertAction("OK", bold = true, onClick = QuickShareModel::problemSeen)))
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
                title = { Text("Quick Share", fontWeight = FontWeight.SemiBold, color = tl.text) },
            )
        },
    ) { pad ->
        Column(
            Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState()).padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Text(
                "Send files to nearby phones and computers, or get files from them. They don't need TerraLink, and the files don't go over the internet.",
                color = tl.secondary, fontSize = 14.sp, modifier = Modifier.padding(horizontal = 20.dp),
            )
            s.transfer?.let { TransferCard(it) }
            ReceiveCard(s)
            SendCard(s)
            BuiltInLink(s)
            if (s.history.isNotEmpty()) HistoryCard(s.history)
        }
    }
}

// ---- Receive ----

@Composable
private fun ReceiveCard(s: ShareState) {
    val ctx = LocalContext.current
    var renaming by remember { mutableStateOf(false) }
    if (renaming) RenameDialog(s.name) { renaming = false }
    // Only Android 9 and older need it, to save in Downloads.
    val mayWrite = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { if (it) QuickShareModel.setReceiving(true) }
    ShareCard {
        CardTitle(Icons.Filled.Download, "Receive") {
            Switch(
                checked = s.receivingUntil != null,
                onCheckedChange = { on ->
                    val write = Manifest.permission.WRITE_EXTERNAL_STORAGE
                    if (on && QuickShareFiles.savesByPath && ContextCompat.checkSelfPermission(ctx, write) != PackageManager.PERMISSION_GRANTED) {
                        mayWrite.launch(write)
                    } else {
                        QuickShareModel.setReceiving(on)
                    }
                },
                colors = SwitchDefaults.colors(checkedTrackColor = tl.green),
                modifier = Modifier.semantics { contentDescription = "Receive" },
            )
        }
        Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(6.dp)).clickable(enabled = !s.busy, onClickLabel = "Change the name") { renaming = true }) {
            Text("This device's name:", color = tl.secondary, fontSize = 13.sp)
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    s.name, color = tl.text, fontSize = 15.sp, fontWeight = FontWeight.Medium,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                )
                Spacer(Modifier.width(6.dp))
                Icon(Icons.Filled.Edit, null, tint = tl.secondary, modifier = Modifier.size(15.dp))
            }
        }
        if (s.receivingUntil != null) {
            var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
            LaunchedEffect(s.receivingUntil) {
                while (true) {
                    now = System.currentTimeMillis()
                    delay(5_000)
                }
            }
            val minutes = ((s.receivingUntil - now + 59_999) / 60_000).coerceIn(1, 10)
            Note("Visible for $minutes more ${if (minutes == 1L) "minute" else "minutes"}. Anyone on the same Wi-Fi can see this name.")
            Note("On the other device, share a file, choose Quick Share and pick this name. You'll be asked before anything is saved to Downloads.")
            Note("Seeing this phone twice? Turn off visibility in the phone's Quick Share settings.")
        } else {
            Note("Turn on to let nearby devices find this one for 10 minutes.")
        }
    }
}

@Composable
private fun RenameDialog(current: String, onDismiss: () -> Unit) {
    var text by remember { mutableStateOf(current) }
    fun save() {
        QuickShareModel.rename(text)
        onDismiss()
    }
    IosAlert(
        title = "Name in Quick Share",
        message = "Separate from your TerraLink name.",
        onDismiss = onDismiss,
        actions = listOf(AlertAction("Cancel", onClick = onDismiss), AlertAction("Save", bold = true, onClick = ::save)),
    ) {
        IosFieldGroup(
            listOf(
                IosField(
                    text, { text = it.take(60) }, "Name",
                    keyboard = KeyboardOptions(imeAction = ImeAction.Done), actions = KeyboardActions(onDone = { save() }),
                ),
            ),
        )
    }
}

// ---- Send ----

@Composable
private fun SendCard(s: ShareState) {
    val ctx = LocalContext.current
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { QuickShareModel.pick(it) }
    ShareCard {
        CardTitle(Icons.AutoMirrored.Filled.Send, "Send") {
            TextButton(onClick = { picker.launch(arrayOf("*/*")) }, enabled = !s.busy) {
                Text(if (s.picked.isEmpty()) "Choose Files…" else "Add Files…")
            }
        }
        if (s.picked.isEmpty()) {
            Note("Choose files first, up to 4 GB each. Then pick a device, or scan a code with it.")
            return@ShareCard
        }
        Column {
            s.picked.forEach { f ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Icon(Icons.AutoMirrored.Filled.InsertDriveFile, null, tint = tl.secondary, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(f.name, color = tl.text, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.MiddleEllipsis, modifier = Modifier.weight(1f))
                    Spacer(Modifier.width(8.dp))
                    Text(bytes(ctx, f.size), color = tl.secondary, fontSize = 13.sp)
                    IconButton(onClick = { QuickShareModel.unpick(f) }, enabled = !s.busy, modifier = Modifier.size(40.dp)) {
                        Icon(Icons.Filled.Cancel, "Remove ${f.name}", tint = tl.secondary, modifier = Modifier.size(18.dp))
                    }
                }
            }
        }
        HorizontalDivider(thickness = 0.5.dp, color = tl.separator)
        Text("Nearby devices", color = tl.text, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
        if (s.devices.isEmpty()) Waiting("Looking…")
        s.devices.forEach { d ->
            Row(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).background(tl.card2.copy(alpha = 0.6f))
                    .clickable(enabled = !s.busy) { QuickShareModel.send(d) }.padding(12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(symbol(d.kind), null, tint = tl.text, modifier = Modifier.size(20.dp))
                Spacer(Modifier.width(10.dp))
                Text(d.name, color = tl.text, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                Text("Send", color = if (s.busy) tl.secondary else tl.accent, fontSize = 15.sp, fontWeight = FontWeight.Medium)
            }
        }
        Note("Put both devices on the same Wi-Fi. If a phone doesn't appear, scan the code with it.")
        s.code?.let { code ->
            KeepScreenOn()
            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(6.dp)) {
                QrCode(code, Modifier.size(200.dp).alpha(if (s.busy) 0.2f else 1f))
                Text("Scan with the phone's camera", color = tl.secondary, fontSize = 12.sp)
            }
        }
    }
}

/** Otherwise the screen goes dark while the other person gets their camera out. */
@Composable
private fun KeepScreenOn() {
    val view = LocalView.current
    DisposableEffect(view) {
        view.keepScreenOn = true
        onDispose { view.keepScreenOn = false }
    }
}

/** Always dark on white, with the empty border that scanners need. */
@Composable
private fun QrCode(squares: List<List<Boolean>>, modifier: Modifier) {
    Canvas(modifier.clip(RoundedCornerShape(6.dp)).background(Color.White).semantics { contentDescription = "Quick Share QR code" }) {
        val border = 3
        val side = size.minDimension / (squares.size + 2 * border)
        // One path, so no hairlines show between squares.
        val dark = Path()
        squares.forEachIndexed { y, row ->
            row.forEachIndexed { x, on ->
                if (on) dark.addRect(Rect(Offset((x + border) * side, (y + border) * side), Size(side, side)))
            }
        }
        drawPath(dark, Color.Black)
    }
}

/** The phone's own Quick Share can also connect without a shared Wi-Fi. */
@Composable
private fun BuiltInLink(s: ShareState) {
    val ctx = LocalContext.current
    val canReceive = remember { QuickShareFiles.builtInCanReceive(ctx) }
    if (s.busy || (s.picked.isEmpty() && !canReceive)) return
    TextButton(
        onClick = { if (s.picked.isEmpty()) QuickShareFiles.receiveBuiltIn(ctx) else QuickShareFiles.sendBuiltIn(ctx, s.picked) },
        modifier = Modifier.padding(horizontal = 12.dp),
    ) { Text("Trouble connecting? Use this phone's Quick Share", fontSize = 13.sp) }
}

// ---- A transfer ----

@Composable
private fun TransferCard(t: ShareTransfer) {
    val ctx = LocalContext.current
    ShareCard {
        Row(verticalAlignment = Alignment.Top) {
            Icon(symbol(t.kind), null, tint = tl.text, modifier = Modifier.size(26.dp))
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text(
                    when {
                        t.step == ShareStep.ASKING && !t.sending -> "${t.device} wants to send you ${fileCount(t.files.size)}"
                        t.sending -> "To ${t.device}"
                        else -> "From ${t.device}"
                    },
                    color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold,
                )
                Text(
                    "${fileNames(t.files.map { it.name })} · ${bytes(ctx, t.total)}",
                    color = tl.secondary, fontSize = 14.sp, maxLines = 2, overflow = TextOverflow.Ellipsis,
                )
            }
            if (!t.active) {
                IconButton(onClick = QuickShareModel::dismissTransfer, modifier = Modifier.size(40.dp)) {
                    Icon(Icons.Filled.Close, "Close", tint = tl.secondary)
                }
            }
        }
        when (t.step) {
            ShareStep.CONNECTING -> {
                Waiting("Connecting…")
                Buttons { CancelButton() }
            }
            ShareStep.ASKING -> {
                t.code?.let {
                    Text(it, color = tl.text, fontSize = 28.sp, fontWeight = FontWeight.SemiBold, fontFamily = FontFamily.Monospace)
                    Note("Check that the other device shows the same code.")
                }
                if (t.sending) {
                    Waiting("Waiting for an answer…")
                    Buttons { CancelButton() }
                } else {
                    Buttons {
                        TextButton(onClick = { QuickShareModel.answer(false) }) { Text("Decline") }
                        Button(onClick = { QuickShareModel.answer(true) }) { Text("Accept") }
                    }
                }
            }
            ShareStep.MOVING -> {
                LinearProgressIndicator(
                    progress = { (t.doneBytes.toFloat() / t.total.coerceAtLeast(1)).coerceIn(0f, 1f) },
                    color = tl.accent, trackColor = tl.card2, modifier = Modifier.fillMaxWidth(),
                )
                val speed = if (t.bytesPerSec > 0) " · ${bytes(ctx, t.bytesPerSec)}/s" else ""
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("${bytes(ctx, t.doneBytes)} of ${bytes(ctx, t.total)}$speed", color = tl.secondary, fontSize = 14.sp, modifier = Modifier.weight(1f))
                    CancelButton()
                }
            }
            ShareStep.DONE -> {
                IconLine(Icons.Filled.CheckCircle, if (t.sending) "Sent" else "Saved to Downloads", tl.green)
                if (t.saved.isNotEmpty()) {
                    Buttons {
                        if (t.saved.size == 1) {
                            TextButton(onClick = { QuickShareModel.openFile(ctx, t.saved[0], t.files.firstOrNull()?.name.orEmpty()) }) { Text("Open") }
                        }
                        TextButton(onClick = { QuickShareModel.showFiles(ctx, t.saved) }) { Text("Show in folder") }
                    }
                }
            }
            ShareStep.FAILED -> IconLine(Icons.Filled.Warning, t.why, tl.orange)
        }
    }
}

@Composable
private fun CancelButton() = TextButton(onClick = QuickShareModel::cancel) { Text("Cancel") }

/** Over the other screens, so a question isn't missed. */
@Composable
fun QuickShareBanner(modifier: Modifier = Modifier, onShow: () -> Unit) {
    val s by QuickShareModel.state.collectAsStateWithLifecycle()
    val t = s.request ?: return
    Surface(modifier.padding(16.dp).fillMaxWidth(), shape = RoundedCornerShape(12.dp), color = tl.card2, shadowElevation = 6.dp) {
        Row(Modifier.padding(start = 14.dp, end = 8.dp, top = 6.dp, bottom = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(symbol(t.kind), null, tint = tl.text, modifier = Modifier.size(20.dp))
            Spacer(Modifier.width(10.dp))
            Text(
                "${t.device} wants to send you ${fileCount(t.files.size)}", color = tl.text, fontSize = 14.sp,
                maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
            )
            Spacer(Modifier.width(8.dp))
            Button(onClick = onShow) { Text("Show") }
        }
    }
}

// ---- History ----

@Composable
private fun HistoryCard(history: List<ShareRecord>) {
    val ctx = LocalContext.current
    ShareCard {
        CardTitle(Icons.Filled.History, "History") { TextButton(onClick = QuickShareModel::clearHistory) { Text("Clear") } }
        history.forEach { r ->
            Row(verticalAlignment = Alignment.Top) {
                Icon(if (r.sent) Icons.Filled.ArrowUpward else Icons.Filled.ArrowDownward, null, tint = tl.secondary, modifier = Modifier.padding(top = 2.dp).size(16.dp))
                Spacer(Modifier.width(10.dp))
                Column(Modifier.weight(1f)) {
                    Text(fileNames(r.files), color = tl.text, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
                    val date = DateUtils.formatDateTime(ctx, r.date, DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_TIME or DateUtils.FORMAT_ABBREV_MONTH)
                    Text("${if (r.sent) "To" else "From"} ${r.device} · ${bytes(ctx, r.bytes)} · $date", color = tl.secondary, fontSize = 12.sp)
                    r.problem?.let { Text(it, color = tl.orange, fontSize = 12.sp) }
                }
                if (r.saved.isNotEmpty()) {
                    IconButton(onClick = { QuickShareModel.showFiles(ctx, r.saved) }, modifier = Modifier.size(40.dp)) {
                        Icon(Icons.Outlined.FolderOpen, "Show in folder", tint = tl.accent, modifier = Modifier.size(20.dp))
                    }
                }
            }
        }
    }
}

// ---- Shared bits ----

@Composable
private fun ShareCard(content: @Composable ColumnScope.() -> Unit) = GroupCard {
    Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp), content = content)
}

@Composable
private fun CardTitle(icon: ImageVector, title: String, trailing: @Composable () -> Unit) {
    Row(Modifier.fillMaxWidth().height(40.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(icon, null, tint = tl.text, modifier = Modifier.size(20.dp))
        Spacer(Modifier.width(8.dp))
        Text(title, color = tl.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
        trailing()
    }
}

@Composable
private fun Note(text: String) = Text(text, color = tl.secondary, fontSize = 13.sp, lineHeight = 18.sp)

@Composable
private fun Waiting(text: String) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = tl.secondary)
        Spacer(Modifier.width(10.dp))
        Text(text, color = tl.secondary, fontSize = 15.sp)
    }
}

@Composable
private fun IconLine(icon: ImageVector, text: String, color: Color) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Icon(icon, null, tint = color, modifier = Modifier.size(20.dp))
        Spacer(Modifier.width(8.dp))
        Text(text, color = color, fontSize = 15.sp)
    }
}

@Composable
private fun Buttons(content: @Composable () -> Unit) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End), verticalAlignment = Alignment.CenterVertically) { content() }
}

private fun symbol(kind: QuickShareKind): ImageVector = when (kind) {
    QuickShareKind.PHONE -> Icons.Filled.Smartphone
    QuickShareKind.TABLET -> Icons.Filled.Tablet
    QuickShareKind.LAPTOP -> Icons.Filled.Laptop
    QuickShareKind.UNKNOWN -> Icons.AutoMirrored.Filled.HelpOutline
}

private fun bytes(ctx: Context, n: Long): String = Formatter.formatShortFileSize(ctx, n)

private fun fileNames(names: List<String>): String = when (names.size) {
    0 -> "No files"
    1 -> names[0]
    else -> "${names[0]} and ${names.size - 1} more"
}
