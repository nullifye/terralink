package my.rfhn.app.terralink.ui

import android.Manifest
import android.content.ClipboardManager
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.net.Uri
import android.text.format.DateUtils
import android.text.format.Formatter
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.HelpOutline
import androidx.compose.material.icons.automirrored.filled.InsertDriveFile
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Cancel
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ContentPaste
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Laptop
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.Notes
import androidx.compose.material.icons.filled.PriorityHigh
import androidx.compose.material.icons.filled.Smartphone
import androidx.compose.material.icons.filled.Tablet
import androidx.compose.material.icons.filled.WifiOff
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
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
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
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
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import my.rfhn.app.terralink.quickshare.PickedFile
import my.rfhn.app.terralink.quickshare.QuickShareBle
import my.rfhn.app.terralink.quickshare.QuickShareFiles
import my.rfhn.app.terralink.quickshare.QuickShareModel
import my.rfhn.app.terralink.quickshare.ShareRecord
import my.rfhn.app.terralink.quickshare.ShareState
import my.rfhn.app.terralink.quickshare.ShareStep
import my.rfhn.app.terralink.quickshare.ShareTransfer
import my.rfhn.app.terralink.quickshare.fileNames
import my.rfhn.app.terralink.quickshare.summary
import my.rfhn.app.terralink.quickshare.timeLeft
import my.rfhn.app.terralink.quickshare.whatIsSent
import uniffi.terralink_core.QuickShareKind
import uniffi.terralink_core.quickShareDescribe

/** More of a received text would only make the page slow. */
private const val MAX_SHOWN = 20_000

/** White on these reads well in both themes. */
private val Good = Color(0xFF1F7A38)
private val Bad = Color(0xFFB34700)

/** Quick Share, one step at a time: the same steps and words as in the Mac and Windows apps. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun QuickShareScreen(onBack: () -> Unit) {
    val ctx = LocalContext.current
    val s by QuickShareModel.state.collectAsStateWithLifecycle()
    var receiveOpen by rememberSaveable { mutableStateOf(false) }
    s.problem?.let { text ->
        IosAlert("Quick Share", text, onDismiss = QuickShareModel::problemSeen, actions = listOf(AlertAction("OK", bold = true, onClick = QuickShareModel::problemSeen)))
    }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { QuickShareModel.pick(it) }
    val pickFiles = { picker.launch(arrayOf("*/*")) }
    // Only Android 9 and older need it, to save in Downloads.
    val mayWrite = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        if (it) {
            QuickShareModel.setReceiving(true)
            receiveOpen = true
        }
    }
    // For devices without a shared Wi-Fi. Without it, the shared Wi-Fi still works.
    var asked by rememberSaveable { mutableStateOf(false) }
    var then by remember { mutableStateOf<(() -> Unit)?>(null) }
    val mayConnect = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        then?.invoke()
        then = null
    }
    val nearby = { go: () -> Unit ->
        val missing = QuickShareBle.missingPermissions(ctx)
        if (missing.isEmpty() || asked) {
            go()
        } else {
            asked = true
            then = go
            mayConnect.launch(missing.toTypedArray())
        }
    }
    val receive = {
        val write = Manifest.permission.WRITE_EXTERNAL_STORAGE
        if (QuickShareFiles.savesByPath && ContextCompat.checkSelfPermission(ctx, write) != PackageManager.PERMISSION_GRANTED) {
            mayWrite.launch(write)
        } else {
            nearby {
                if (QuickShareModel.state.value.receivingUntil == null) QuickShareModel.setReceiving(true)
                receiveOpen = true
            }
        }
    }
    val choose = { nearby(pickFiles) }
    // Read only when asked to: Android tells the person each time.
    val paste = { nearby { QuickShareModel.paste(ctx.getSystemService(ClipboardManager::class.java)?.primaryClip) } }

    val t = s.transfer
    val sending = t == null && s.ready
    val receiving = t == null && !sending && receiveOpen && s.receivingUntil != null
    // A transfer goes on when the screen is left.
    val back: () -> Unit = {
        when {
            t != null && !t.active -> QuickShareModel.dismissTransfer()
            sending && !s.busy -> QuickShareModel.clearPicked()
            receiving -> receiveOpen = false
            else -> onBack()
        }
    }
    BackHandler(onBack = back)

    Scaffold(
        containerColor = tl.bg,
        contentWindowInsets = WindowInsets(0),
        topBar = {
            TopAppBar(
                windowInsets = WindowInsets(0),
                colors = TopAppBarDefaults.topAppBarColors(containerColor = tl.bg),
                navigationIcon = {
                    IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back", tint = tl.accent) }
                },
                title = {
                    val title = when {
                        t != null && t.step == ShareStep.MOVING -> if (t.sending) "Sending" else "Receiving"
                        t != null -> if (t.sending) "Send" else "Receive"
                        sending -> "Send"
                        receiving -> "Receive"
                        else -> "Quick Share"
                    }
                    Text(title, fontWeight = FontWeight.SemiBold, color = tl.text)
                },
            )
        },
    ) { pad ->
        Box(Modifier.fillMaxSize().padding(pad)) {
            when {
                t != null -> when (t.step) {
                    ShareStep.CONNECTING, ShareStep.ASKING -> AskPage(t)
                    // A text is there at once, so a page for that would only flash by.
                    ShareStep.MOVING -> if (t.text != null) AskPage(t) else MovingPage(t)
                    ShareStep.DONE -> if (!t.sending && t.content != null) TextPage(t.device, t.content) else DonePage(t)
                    ShareStep.FAILED -> FailedPage(t)
                }
                sending -> SendPage(s, choose)
                receiving -> ReceivePage(s)
                else -> StartPage(s, choose, paste, receive)
            }
        }
    }
}

// ---- Start ----

@Composable
private fun StartPage(s: ShareState, onSend: () -> Unit, onPaste: () -> Unit, onReceive: () -> Unit) {
    val ctx = LocalContext.current
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Tile(Icons.Filled.ArrowUpward, Color.White, "Send files", "Choose files, then a device", tl.accent, Color.White, Color.White, onSend)
        Tile(Icons.Filled.ContentPaste, tl.accent, "Paste", "Send copied text, a link, a picture or files", tl.card, tl.text, tl.secondary, onPaste)
        val left = timeLeftVisible(s)
        Tile(
            Icons.Filled.ArrowDownward, tl.accent,
            if (left != null) "Receiving is on" else "Receive",
            if (left != null) "Visible for ${clock(left)} more minutes" else "Be visible to nearby devices for 10 minutes",
            tl.card, tl.text, tl.secondary, onReceive,
        )
        Note("Works with any phone or computer that has Quick Share. Nothing goes over the internet.", Modifier.padding(horizontal = 4.dp))
        BuiltInLink("Trouble connecting? Use this phone's Quick Share", ShareState())
        if (s.history.isNotEmpty()) {
            Row(Modifier.fillMaxWidth().padding(start = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("Recent", color = tl.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                TextButton(onClick = QuickShareModel::clearHistory) { Text("Clear") }
            }
            Card(Modifier.fillMaxWidth()) {
                s.history.forEachIndexed { i, r ->
                    if (i > 0) RowDivider(68.dp)
                    RecentRow(ctx, r)
                }
            }
        }
    }
}

@Composable
private fun Tile(icon: ImageVector, tint: Color, title: String, text: String, bg: Color, fg: Color, sub: Color, onClick: () -> Unit) {
    Column(
        Modifier.fillMaxWidth().heightIn(min = 132.dp).clip(RoundedCornerShape(22.dp)).background(bg).clickable(onClick = onClick).padding(20.dp),
        verticalArrangement = Arrangement.SpaceBetween,
    ) {
        Icon(icon, null, tint = tint, modifier = Modifier.size(38.dp))
        Column(Modifier.padding(top = 14.dp)) {
            Text(title, color = fg, fontSize = 26.sp, fontWeight = FontWeight.Bold)
            Text(text, color = sub, fontSize = 16.sp, fontWeight = FontWeight.Medium)
        }
    }
}

@Composable
private fun RecentRow(ctx: Context, r: ShareRecord) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        val (icon, color) = when {
            r.problem != null -> Icons.Filled.PriorityHigh to Bad
            r.sent -> Icons.Filled.ArrowUpward to Color(0xFF0062CC)
            else -> Icons.Filled.ArrowDownward to Good
        }
        Box(Modifier.size(42.dp).clip(RoundedCornerShape(10.dp)).background(color), contentAlignment = Alignment.Center) {
            Icon(icon, if (r.sent) "Sent" else "Received", tint = Color.White, modifier = Modifier.size(22.dp))
        }
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(fileNames(r.files), color = tl.text, fontSize = 16.sp, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
            Text("${if (r.sent) "To" else "From"} ${r.device} · ${dateText(ctx, r.date)}", color = tl.secondary, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            r.problem?.let { Text(it, color = tl.orange, fontSize = 13.sp, maxLines = 2, overflow = TextOverflow.Ellipsis) }
        }
        val action: Pair<String, () -> Unit>? = when {
            r.sent && (r.sources.isNotEmpty() || r.text != null) -> (if (r.problem == null) "Resend" else "Retry") to { QuickShareModel.resend(r) }
            r.text != null -> "Show" to { QuickShareModel.showText(r) }
            r.saved.size == 1 -> "Open" to { QuickShareModel.openFile(ctx, r.saved[0], r.files.firstOrNull().orEmpty()) }
            r.saved.isNotEmpty() -> "Show" to { QuickShareModel.showFiles(ctx, r.saved) }
            else -> null
        }
        action?.let { (label, run) ->
            Spacer(Modifier.width(8.dp))
            Box(
                Modifier.height(36.dp).clip(RoundedCornerShape(50)).background(tl.card2).clickable(onClick = run).padding(horizontal = 14.dp),
                contentAlignment = Alignment.Center,
            ) { Text(label, color = tl.accent, fontSize = 14.sp, fontWeight = FontWeight.SemiBold) }
        }
    }
}

// ---- Send ----

@Composable
private fun SendPage(s: ShareState, onAdd: () -> Unit) {
    val ctx = LocalContext.current
    var editing by rememberSaveable { mutableStateOf(false) }
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        val text = s.pickedText
        if (text != null) TextCard(text, s.busy) else Card(Modifier.fillMaxWidth()) {
            Row(Modifier.padding(start = 14.dp, end = 6.dp, top = 10.dp, bottom = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                Thumbnails(s.picked)
                Spacer(Modifier.width(14.dp))
                Column(Modifier.weight(1f)) {
                    Text(
                        if (s.picked.size == 1) s.picked[0].name else "${s.picked.size} files",
                        color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.MiddleEllipsis,
                    )
                    Text(bytes(ctx, s.picked.sumOf { it.size }), color = tl.secondary, fontSize = 14.sp)
                }
                TextButton(onClick = { editing = !editing }, enabled = !s.busy) { Text(if (editing) "Done" else "Edit", fontSize = 16.sp) }
            }
            if (editing) {
                s.picked.forEach { f ->
                    RowDivider(14.dp)
                    Row(Modifier.padding(start = 14.dp, end = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(f.name, color = tl.text, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.MiddleEllipsis, modifier = Modifier.weight(1f))
                        Spacer(Modifier.width(8.dp))
                        Text(bytes(ctx, f.size), color = tl.secondary, fontSize = 13.sp)
                        IconButton(onClick = { QuickShareModel.unpick(f) }, enabled = !s.busy) {
                            Icon(Icons.Filled.Cancel, "Remove ${f.name}", tint = tl.secondary, modifier = Modifier.size(20.dp))
                        }
                    }
                }
                RowDivider(14.dp)
                TextButton(onClick = onAdd, enabled = !s.busy, modifier = Modifier.padding(horizontal = 4.dp)) { Text("Add Files…", fontSize = 16.sp) }
            }
        }
        Card(Modifier.fillMaxWidth()) {
            Column(Modifier.padding(horizontal = 8.dp, vertical = 14.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(Modifier.padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text("Tap a device", color = tl.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                    CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp, color = tl.secondary)
                    Spacer(Modifier.width(8.dp))
                    Text(if (s.starting) "Connecting…" else "Looking…", color = tl.secondary, fontSize = 14.sp)
                }
                if (s.devices.isEmpty()) {
                    Note("Nearby devices appear here. On a computer, turn on receiving first.", Modifier.padding(horizontal = 8.dp))
                }
                s.devices.chunked(3).forEach { row ->
                    Row(verticalAlignment = Alignment.Top) {
                        row.forEach { d ->
                            Column(
                                Modifier.weight(1f).clip(RoundedCornerShape(12.dp)).clickable(enabled = !s.busy && text?.isBlank() != true) { QuickShareModel.send(d) }.padding(4.dp),
                                horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                DeviceCircle(d.kind, 72.dp)
                                Text(
                                    d.name, color = tl.text, fontSize = 14.sp, lineHeight = 18.sp, fontWeight = FontWeight.Medium,
                                    textAlign = TextAlign.Center, maxLines = 2, overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                        repeat(3 - row.size) { Spacer(Modifier.weight(1f)) }
                    }
                }
            }
        }
        s.code?.let { code ->
            KeepScreenOn()
            Card(Modifier.fillMaxWidth()) {
                Column(Modifier.fillMaxWidth().padding(18.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    QrCode(code, Modifier.size(212.dp).alpha(if (s.busy) 0.2f else 1f))
                    Column(horizontalAlignment = Alignment.CenterHorizontally) {
                        Text("Phone not listed?", color = tl.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
                        Note(if (text != null) "Scan this with its camera to get the text." else "Scan this with its camera and the files start by themselves.", center = true)
                    }
                }
            }
        }
        Note(
            if (QuickShareBle.supported) "With Wi-Fi and Bluetooth switched on, a phone doesn't need the same Wi-Fi as another phone or a Windows PC. Other pairs, and any Mac, need the same Wi-Fi."
            else "Both devices need the same Wi-Fi.",
            Modifier.fillMaxWidth(), center = true,
        )
        if (!s.busy) BuiltInLink("Trouble connecting? Use this phone's Quick Share", s)
    }
}

/** The text to send: how it starts, and all of it to change. */
@Composable
private fun TextCard(text: String, busy: Boolean) {
    var editing by rememberSaveable { mutableStateOf(false) }
    val about = remember(text) { quickShareDescribe(text) }
    Card(Modifier.fillMaxWidth()) {
        Row(Modifier.padding(start = 14.dp, end = 6.dp, top = 10.dp, bottom = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(46.dp).clip(RoundedCornerShape(10.dp)).background(tl.card2), contentAlignment = Alignment.Center) {
                Icon(if (about.link) Icons.Filled.Link else Icons.Filled.Notes, null, tint = tl.secondary, modifier = Modifier.size(22.dp))
            }
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f)) {
                Text(
                    if (about.link) about.title else "Text", color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold,
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
                Text(if (about.link) "Link" else about.title, color = tl.secondary, fontSize = 14.sp)
            }
            TextButton(onClick = { editing = !editing }, enabled = !busy) { Text(if (editing) "Done" else "Edit", fontSize = 16.sp) }
        }
        if (editing) {
            OutlinedTextField(
                text, QuickShareModel::editText, Modifier.fillMaxWidth().padding(start = 14.dp, end = 14.dp, bottom = 14.dp),
                enabled = !busy, minLines = 3, maxLines = 10,
            )
        } else {
            RowDivider(14.dp)
            Text(
                text.trim().take(1_000), color = tl.text, fontSize = 15.sp, lineHeight = 21.sp, maxLines = 5, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(14.dp),
            )
        }
    }
}

/** Up to two pictures of the files, one over the other. */
@Composable
private fun Thumbnails(files: List<PickedFile>) {
    val ctx = LocalContext.current
    val some = files.take(2)
    Box(Modifier.width(if (some.size > 1) 70.dp else 46.dp).height(46.dp)) {
        some.forEachIndexed { i, f ->
            val picture by produceState<Bitmap?>(null, f.uri) { value = withContext(Dispatchers.IO) { QuickShareFiles.thumbnail(ctx, f.uri) } }
            Box(
                Modifier.padding(start = (24 * i).dp).size(46.dp).clip(RoundedCornerShape(10.dp)).background(tl.card2).border(1.5.dp, tl.card, RoundedCornerShape(10.dp)),
                contentAlignment = Alignment.Center,
            ) {
                picture?.let { Image(it.asImageBitmap(), null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop) }
                    ?: Icon(Icons.AutoMirrored.Filled.InsertDriveFile, null, tint = tl.secondary, modifier = Modifier.size(22.dp))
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
private fun BuiltInLink(text: String, s: ShareState) {
    val ctx = LocalContext.current
    val canReceive = remember { QuickShareFiles.builtInCanReceive(ctx) }
    if (!s.ready && !canReceive) return
    TextButton(
        onClick = {
            when {
                s.pickedText != null -> QuickShareFiles.sendBuiltIn(ctx, s.pickedText)
                s.picked.isNotEmpty() -> QuickShareFiles.sendBuiltIn(ctx, s.picked)
                else -> QuickShareFiles.receiveBuiltIn(ctx)
            }
        },
        modifier = Modifier.fillMaxWidth(),
    ) { Text(text, fontSize = 14.sp) }
}

// ---- Receive ----

@Composable
private fun ReceivePage(s: ShareState) {
    var renaming by remember { mutableStateOf(false) }
    if (renaming) RenameDialog(s.name) { renaming = false }
    val left = timeLeftVisible(s) ?: 0
    Steps(
        buttons = {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                BigButton("Stop", ButtonLook.PLAIN, Modifier.weight(1f)) { QuickShareModel.setReceiving(false) }
                BigButton("Add 10 minutes", ButtonLook.SOFT, Modifier.weight(1f), onClick = QuickShareModel::addTime)
            }
        },
    ) {
        Box(Modifier.padding(top = 16.dp).size(264.dp), contentAlignment = Alignment.Center) {
            Pulse()
            Ring(left.toFloat() / s.receivingFor, 206.dp, 8.dp)
            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                Text(clock(left), color = tl.text, fontSize = 46.sp, fontWeight = FontWeight.Bold, style = Numbers)
                Text("minutes left", color = tl.secondary, fontSize = 15.sp)
            }
        }
        Text("Others nearby see this phone as", color = tl.secondary, fontSize = 15.sp, modifier = Modifier.padding(top = 20.dp))
        Row(
            Modifier.heightIn(min = 44.dp).clip(RoundedCornerShape(10.dp)).clickable(onClickLabel = "Change the name") { renaming = true }.padding(horizontal = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(s.name, color = tl.text, fontSize = 21.sp, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
            Spacer(Modifier.width(8.dp))
            Icon(Icons.Filled.Edit, null, tint = tl.accent, modifier = Modifier.size(18.dp))
        }
        Card(Modifier.fillMaxWidth().padding(top = 14.dp)) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text("On the other device", color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
                Text("Share a file or text, choose Quick Share and pick this name. You'll be asked before anything is saved.", color = tl.text, fontSize = 15.sp, lineHeight = 22.sp)
                Note("Seeing this phone twice? Turn off visibility in the phone's Quick Share settings.")
            }
        }
    }
}

/** Rings going out, as a sign that the phone can be seen. */
@Composable
private fun Pulse() {
    val color = tl.accent
    val out by rememberInfiniteTransition(label = "visible").animateFloat(0f, 1f, infiniteRepeatable(tween(2_400), RepeatMode.Restart), label = "ring")
    Box(Modifier.fillMaxSize().clip(CircleShape).background(color.copy(alpha = 0.08f)))
    Box(
        Modifier.fillMaxSize().graphicsLayer {
            scaleX = 0.76f + 0.24f * out
            scaleY = scaleX
            alpha = 0.5f * (1 - out)
        }.border(2.dp, color, CircleShape),
    )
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

// ---- A transfer ----

/** Connecting, then the code: the same on both sides, with other buttons. */
@Composable
private fun AskPage(t: ShareTransfer) {
    val ctx = LocalContext.current
    Steps(
        buttons = {
            val moving = t.step == ShareStep.MOVING
            if (t.sending || moving) {
                Row(Modifier.fillMaxWidth().padding(bottom = 6.dp), horizontalArrangement = Arrangement.Center, verticalAlignment = Alignment.CenterVertically) {
                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = tl.secondary)
                    Spacer(Modifier.width(10.dp))
                    val status = when {
                        moving -> if (t.sending) "Sending…" else "Receiving…"
                        t.step == ShareStep.CONNECTING -> "Connecting…"
                        else -> "Waiting for an answer…"
                    }
                    Text(status, color = tl.secondary, fontSize = 16.sp)
                }
                BigButton("Cancel", ButtonLook.PLAIN, onClick = QuickShareModel::cancel)
            } else {
                BigButton("Accept", ButtonLook.MAIN) { QuickShareModel.answer(true) }
                BigButton("Decline", ButtonLook.PLAIN) { QuickShareModel.answer(false) }
            }
        },
    ) {
        Spacer(Modifier.height(14.dp))
        DeviceCircle(t.kind, 92.dp)
        BigTitle(if (t.sending) "Sending to ${t.device}" else "${t.device} wants to send you ${whatIsSent(t)}")
        Text(
            t.text?.title ?: "${fileNames(t.files.map { it.name })} · ${bytes(ctx, t.total)}", color = tl.secondary, fontSize = 16.sp, textAlign = TextAlign.Center,
            maxLines = 3, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(top = 6.dp),
        )
        t.code?.let { code ->
            Row(
                Modifier.padding(top = 30.dp).semantics(mergeDescendants = true) { contentDescription = "Code $code" },
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                code.forEach { digit ->
                    Box(Modifier.width(62.dp).height(80.dp).clip(RoundedCornerShape(14.dp)).background(tl.card), contentAlignment = Alignment.Center) {
                        Text("$digit", color = tl.text, fontSize = 42.sp, fontWeight = FontWeight.Bold)
                    }
                }
            }
            Text(
                "Continue only if the other device shows the same code.", color = tl.text, fontSize = 16.sp, lineHeight = 23.sp,
                textAlign = TextAlign.Center, modifier = Modifier.padding(top = 18.dp).width(290.dp),
            )
        }
    }
}

@Composable
private fun MovingPage(t: ShareTransfer) {
    val ctx = LocalContext.current
    Steps(
        buttons = {
            Note("You can lock the phone or leave this screen.", Modifier.fillMaxWidth(), center = true)
            BigButton("Cancel", ButtonLook.PLAIN, onClick = QuickShareModel::cancel)
        },
    ) {
        Text("${if (t.sending) "To" else "From"} ${t.device}", color = tl.text, fontSize = 17.sp, fontWeight = FontWeight.Medium, textAlign = TextAlign.Center)
        Box(Modifier.padding(top = 18.dp).size(232.dp), contentAlignment = Alignment.Center) {
            val part by animateFloatAsState(t.doneBytes.toFloat() / t.total.coerceAtLeast(1), tween(250), label = "progress")
            Ring(part, 232.dp, 16.dp)
            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                Text("${t.percent}%", color = tl.text, fontSize = 54.sp, fontWeight = FontWeight.Bold, style = Numbers)
                Text("${bytes(ctx, t.doneBytes)} of ${bytes(ctx, t.total)}", color = tl.secondary, fontSize = 15.sp)
            }
        }
        Text(timeLeft(t) ?: "Starting…", color = tl.text, fontSize = 20.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(top = 18.dp))
        if (t.bytesPerSec > 0) Text("${bytes(ctx, t.bytesPerSec)}/s", color = tl.secondary, fontSize = 15.sp)
        if (t.slowWifi) Note(SLOW_WIFI, Modifier.padding(top = 6.dp), center = true)
        FileList(t.files.map { it.name }) { i ->
            val done = t.filesDone
            val (text, color) = when {
                i < done -> "Done" to tl.green
                i == done -> "Now" to tl.accent
                else -> "Next" to tl.secondary
            }
            Text(text, color = color, fontSize = 14.sp, fontWeight = FontWeight.Medium, modifier = Modifier.padding(end = 10.dp))
        }
    }
}

@Composable
private fun DonePage(t: ShareTransfer) {
    val ctx = LocalContext.current
    Steps(
        buttons = {
            if (t.sending) {
                BigButton("Send to another device", ButtonLook.SOFT, onClick = QuickShareModel::sendToAnother)
            } else {
                BigButton("Show in folder", ButtonLook.SOFT) { QuickShareModel.showFiles(ctx, t.saved.map { it.place }) }
            }
            BigButton("Done", ButtonLook.MAIN, onClick = QuickShareModel::dismissTransfer)
        },
    ) {
        Spacer(Modifier.height(22.dp))
        BigMark(Icons.Filled.Check, Good)
        BigTitle(if (t.sending) "Sent" else "Saved to Downloads")
        Text(
            "${if (t.text != null) summary(t) else "${if (t.files.size == 1) "1 file" else "${t.files.size} files"} · ${bytes(ctx, t.total)}"} · ${if (t.sending) "To" else "From"} ${t.device}",
            color = tl.secondary, fontSize = 16.sp, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 6.dp),
        )
        val names = if (t.sending) t.files.map { it.name } else t.saved.map { it.name }
        FileList(names) { i ->
            t.saved.getOrNull(i)?.let { f ->
                TextButton(onClick = { QuickShareModel.openFile(ctx, f.place, f.name) }) { Text("Open", fontSize = 16.sp, fontWeight = FontWeight.SemiBold) }
            }
        }
    }
}

/** A received text or link: nothing is copied or opened before the person says so. */
@Composable
private fun TextPage(device: String, text: String) {
    val ctx = LocalContext.current
    val link = remember(text) { quickShareDescribe(text).link }
    Steps(
        buttons = {
            if (link) {
                BigButton("Open link", ButtonLook.MAIN) { openLink(ctx, Uri.parse(text.trim()).normalizeScheme().toString()) }
            }
            BigButton("Copy", if (link) ButtonLook.SOFT else ButtonLook.MAIN) { copyToClipboard(ctx, if (link) text.trim() else text) }
            BigButton("Done", ButtonLook.PLAIN, onClick = QuickShareModel::dismissTransfer)
        },
    ) {
        BigTitle("${if (link) "Link" else "Text"} from $device")
        val color = tl.accent
        val shown = remember(text, color) { linkify(text.trim().take(MAX_SHOWN), color) { openLink(ctx, it) }.text }
        Card(Modifier.fillMaxWidth().padding(top = 22.dp)) {
            SelectionContainer { Text(shown, color = tl.text, fontSize = 17.sp, lineHeight = 25.sp, modifier = Modifier.padding(18.dp)) }
        }
        if (text.trim().length > MAX_SHOWN) {
            Note("Only the beginning is shown. Copy takes all of it.", Modifier.padding(top = 8.dp), center = true)
        }
    }
}

@Composable
private fun FailedPage(t: ShareTransfer) {
    val ctx = LocalContext.current
    Steps(
        buttons = {
            if (t.sending) BigButton("Try again", ButtonLook.MAIN, onClick = QuickShareModel::retry)
            if (t.sending && t.network) {
                BigButton("Use this phone's Quick Share", ButtonLook.SOFT) {
                    if (t.content != null) QuickShareFiles.sendBuiltIn(ctx, t.content) else QuickShareFiles.sendBuiltIn(ctx, t.sources)
                }
            }
            if (!t.sending) BigButton("Done", ButtonLook.MAIN, onClick = QuickShareModel::dismissTransfer)
        },
    ) {
        Spacer(Modifier.height(22.dp))
        BigMark(if (t.network) Icons.Filled.WifiOff else Icons.Filled.PriorityHigh, Bad)
        // The first sentence says what happened, the rest what to do.
        BigTitle(t.why.substringBefore(". ").removeSuffix("."))
        val more = listOfNotNull(
            t.why.substringAfter(". ", "").ifEmpty { null },
            if (t.text == null && t.percent in 1..99) "It stopped at ${t.percent}%, so the files have to be sent again from the beginning." else null,
        )
        if (more.isNotEmpty()) {
            Text(more.last(), color = tl.text, fontSize = 16.sp, lineHeight = 23.sp, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 8.dp))
        }
        if (t.network) {
            Card(Modifier.fillMaxWidth().padding(top = 26.dp)) {
                Column(Modifier.padding(18.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text("What helps", color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
                    Text("Keep both devices on the same Wi-Fi, closer to the router.", color = tl.text, fontSize = 15.sp, lineHeight = 22.sp)
                    if (t.slowWifi) Text(SLOW_WIFI, color = tl.text, fontSize = 15.sp, lineHeight = 22.sp)
                }
            }
        }
    }
}

private const val SLOW_WIFI = "This phone is on slower 2.4 GHz Wi-Fi. A 5 GHz network is faster for big files."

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
                "${t.device} wants to send you ${whatIsSent(t)}", color = tl.text, fontSize = 14.sp,
                maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
            )
            Spacer(Modifier.width(8.dp))
            Button(onClick = onShow) { Text("Show") }
        }
    }
}

// ---- Shared bits ----

private val Numbers = TextStyle(fontFeatureSettings = "tnum")

/** One step: its content in the middle, its buttons always in reach at the bottom. */
@Composable
private fun Steps(buttons: @Composable ColumnScope.() -> Unit, content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxSize().padding(horizontal = 20.dp)) {
        Column(
            Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 16.dp),
            horizontalAlignment = Alignment.CenterHorizontally, content = content,
        )
        Column(Modifier.fillMaxWidth().padding(top = 8.dp, bottom = 20.dp), verticalArrangement = Arrangement.spacedBy(10.dp), content = buttons)
    }
}

private enum class ButtonLook { MAIN, SOFT, PLAIN }

@Composable
private fun BigButton(text: String, look: ButtonLook, modifier: Modifier = Modifier, onClick: () -> Unit) {
    val (bg, fg) = when (look) {
        ButtonLook.MAIN -> tl.accent to Color.White
        ButtonLook.SOFT -> tl.accent.copy(alpha = 0.16f) to tl.accent
        ButtonLook.PLAIN -> tl.card2 to tl.text
    }
    Box(
        modifier.fillMaxWidth().heightIn(min = 54.dp).clip(RoundedCornerShape(14.dp)).background(bg).clickable(onClick = onClick).padding(horizontal = 12.dp),
        contentAlignment = Alignment.Center,
    ) { Text(text, color = fg, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center) }
}

@Composable
private fun BigTitle(text: String) = Text(
    text, color = tl.text, fontSize = 24.sp, lineHeight = 30.sp, fontWeight = FontWeight.Bold, textAlign = TextAlign.Center,
    maxLines = 4, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(top = 18.dp),
)

@Composable
private fun BigMark(icon: ImageVector, color: Color) {
    Box(Modifier.size(112.dp).clip(CircleShape).background(color), contentAlignment = Alignment.Center) {
        Icon(icon, null, tint = Color.White, modifier = Modifier.size(58.dp))
    }
}

@Composable
private fun DeviceCircle(kind: QuickShareKind, size: Dp) {
    Box(Modifier.size(size).clip(CircleShape).background(tl.accent.copy(alpha = 0.14f)), contentAlignment = Alignment.Center) {
        Icon(symbol(kind), null, tint = tl.accent, modifier = Modifier.size(size * 0.46f))
    }
}

/** `part` from 0 to 1, clockwise from the top. */
@Composable
private fun Ring(part: Float, size: Dp, width: Dp) {
    val color = tl.accent
    val inside = tl.card
    Canvas(Modifier.size(size)) {
        val w = width.toPx()
        val area = Size(this.size.width - w, this.size.height - w)
        val at = Offset(w / 2, w / 2)
        drawCircle(inside, radius = this.size.minDimension / 2 - w / 2)
        drawArc(color.copy(alpha = 0.18f), 0f, 360f, false, at, area, style = Stroke(w))
        if (part > 0f) drawArc(color, -90f, 360f * part.coerceIn(0f, 1f), false, at, area, style = Stroke(w, cap = StrokeCap.Round))
    }
}

@Composable
private fun Card(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) =
    Column(modifier.clip(RoundedCornerShape(16.dp)).background(tl.card), content = content)

/** Hundreds of rows would only slow the screen down. */
private const val MAX_ROWS = 50

@Composable
private fun FileList(names: List<String>, trailing: @Composable (Int) -> Unit) {
    if (names.isEmpty()) return
    Card(Modifier.fillMaxWidth().padding(top = 22.dp)) {
        names.take(MAX_ROWS).forEachIndexed { i, name ->
            if (i > 0) RowDivider(16.dp)
            Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(start = 16.dp, end = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(name, color = tl.text, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.MiddleEllipsis, modifier = Modifier.weight(1f))
                Spacer(Modifier.width(8.dp))
                trailing(i)
            }
        }
        if (names.size > MAX_ROWS) Note("and ${names.size - MAX_ROWS} more", Modifier.padding(16.dp))
    }
}

@Composable
private fun Note(text: String, modifier: Modifier = Modifier, center: Boolean = false) = Text(
    text, color = tl.secondary, fontSize = 14.sp, lineHeight = 20.sp, textAlign = if (center) TextAlign.Center else TextAlign.Start, modifier = modifier,
)

/** Milliseconds until this phone stops being visible, counting down; null while it isn't visible. */
@Composable
private fun timeLeftVisible(s: ShareState): Long? {
    val until = s.receivingUntil ?: return null
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(until) {
        while (true) {
            now = System.currentTimeMillis()
            delay(1_000)
        }
    }
    return (until - now).coerceIn(0, s.receivingFor)
}

/** "8:42" */
private fun clock(ms: Long): String = ((ms + 999) / 1_000).let { "${it / 60}:${"${it % 60}".padStart(2, '0')}" }

private fun dateText(ctx: Context, date: Long): String =
    DateUtils.formatDateTime(ctx, date, DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_TIME or DateUtils.FORMAT_ABBREV_MONTH)

private fun symbol(kind: QuickShareKind): ImageVector = when (kind) {
    QuickShareKind.PHONE -> Icons.Filled.Smartphone
    QuickShareKind.TABLET -> Icons.Filled.Tablet
    QuickShareKind.LAPTOP -> Icons.Filled.Laptop
    QuickShareKind.UNKNOWN -> Icons.AutoMirrored.Filled.HelpOutline
}

private fun bytes(ctx: Context, n: Long): String = Formatter.formatShortFileSize(ctx, n)
