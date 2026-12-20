package my.rfhn.app.terralink.ui

import androidx.activity.compose.BackHandler
import android.Manifest
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.height
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Size
import my.rfhn.app.terralink.audio.VoiceFormat
import my.rfhn.app.terralink.audio.VoicePlayer
import my.rfhn.app.terralink.audio.VoiceRecorder
import my.rfhn.app.terralink.core.clipDuration
import uniffi.terralink_core.VoiceInfo
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import android.content.Intent
import android.location.Location
import android.net.Uri
import android.provider.Settings
import androidx.compose.material.icons.filled.LocationOn
import androidx.compose.material.icons.filled.Map
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import kotlinx.coroutines.Job
import my.rfhn.app.terralink.core.LocationFix
import uniffi.terralink_core.SharedLocation
import uniffi.terralink_core.locationFromYou
import uniffi.terralink_core.splitLocation
import java.util.Locale
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.TextButton
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.input.ImeAction
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.material.icons.filled.Bluetooth
import androidx.compose.material.icons.filled.CellTower
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import android.content.ClipData
import android.content.ClipboardManager
import android.os.Build
import android.widget.Toast
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.AccountCircle
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.CallEnd
import androidx.compose.material.icons.filled.PhoneDisabled
import androidx.compose.material.icons.filled.PhoneMissed
import androidx.compose.material.icons.automirrored.filled.CallMade
import androidx.compose.material.icons.automirrored.filled.CallMissedOutgoing
import androidx.compose.material.icons.automirrored.filled.CallReceived
import androidx.compose.material.icons.filled.Forum
import androidx.compose.material.icons.filled.Groups
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Sensors
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import my.rfhn.app.terralink.core.position
import my.rfhn.app.terralink.core.daysOf
import my.rfhn.app.terralink.core.Dates
import java.time.ZoneId
import java.time.LocalDate
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.Lifecycle
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.platform.LocalDensity
import my.rfhn.app.terralink.core.Channel
import my.rfhn.app.terralink.core.NodeRepository
import uniffi.terralink_core.DeliveryStatus
import uniffi.terralink_core.CallMode
import uniffi.terralink_core.CallOutcome
import uniffi.terralink_core.CallRecord
import uniffi.terralink_core.ChatMessage
import java.text.DateFormat
import java.util.Date

/** "E2EE · realme (Android 16) · ~12 m (-68 dBm)": the detail comes from the core. */
private fun chatSubtitle(p: uniffi.terralink_core.PeerInfo): String =
    listOf("E2EE", p.status.chatDetail).filter { it.isNotBlank() }.joinToString(" · ")

/** Shown in a chat whose peer is reached over a Bluetooth link. */
@Composable
private fun BluetoothBanner(canCall: Boolean, callHint: String) {
    Row(
        Modifier.fillMaxWidth().background(tl.indigo.copy(alpha = 0.12f)).padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Filled.Bluetooth, null, tint = tl.indigo, modifier = Modifier.size(16.dp))
        Spacer(Modifier.width(8.dp))
        Text(
            if (canCall) "Bluetooth link: encrypted messages and calls work."
            else "Bluetooth link: encrypted messages work. $callHint.",
            color = tl.text, fontSize = 13.sp,
        )
    }
}

/** Shown at the top of every group chat: those who are away get the messages from another device. */
@Composable
private fun GroupBanner() {
    Row(
        Modifier.fillMaxWidth().background(tl.secondary.copy(alpha = 0.10f)).padding(horizontal = 14.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Filled.Groups, null, tint = tl.secondary, modifier = Modifier.size(16.dp))
        Spacer(Modifier.width(8.dp))
        Text("Members who are away may get messages up to a day later", color = tl.secondary, fontSize = 12.sp)
    }
}

/** Shown in a chat whose route crosses a LoRa radio link. */
@Composable
private fun LoraBanner() {
    Row(
        Modifier.fillMaxWidth().background(tl.amber.copy(alpha = 0.14f)).padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Filled.CellTower, null, tint = tl.amber, modifier = Modifier.size(16.dp))
        Spacer(Modifier.width(8.dp))
        Text(
            "LoRa link: text only, and messages can take a minute. Keep them short.",
            color = tl.text, fontSize = 13.sp,
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChatScreen(channel: Channel, onBack: () -> Unit) {
    val all by NodeRepository.messages.collectAsStateWithLifecycle()
    val peers by NodeRepository.peers.collectAsStateWithLifecycle()
    val known by NodeRepository.known.collectAsStateWithLifecycle()
    val call by NodeRepository.call.collectAsStateWithLifecycle()
    val groups by NodeRepository.groups.collectAsStateWithLifecycle()
    val messages = all[channel.key].orEmpty()
    val earlier = NodeRepository.hasEarlier.collectAsStateWithLifecycle().value[channel.key] == true
    var draft by rememberSaveable(channel.key) { mutableStateOf("") }
    val listState = rememberLazyListState()
    val emergency = channel == Channel.Emergency
    val scope = rememberCoroutineScope()

    // Search: results replace the conversation until one is picked or search is closed.
    var searching by rememberSaveable(channel.key) { mutableStateOf(false) }
    var query by rememberSaveable(channel.key) { mutableStateOf("") }
    var results by remember(channel.key) { mutableStateOf<List<ChatMessage>?>(null) }
    /** A message to bring into view once the list holds it (a search result or the page anchor). */
    var scrollTarget by remember(channel.key) { mutableStateOf<Pair<String, Int>?>(null) }
    var highlighted by remember(channel.key) { mutableStateOf<String?>(null) }
    var loadingEarlier by remember(channel.key) { mutableStateOf(false) }
    fun closeSearch() {
        searching = false
        query = ""
        results = null
    }
    BackHandler(enabled = searching) { closeSearch() }
    LaunchedEffect(query, searching) {
        if (!searching || query.isBlank()) {
            results = null
            return@LaunchedEffect
        }
        delay(250)
        results = withContext(Dispatchers.Default) { NodeRepository.search(channel, query) }
    }

    DisposableEffect(channel.key) {
        NodeRepository.openChannelKey = channel.key
        NodeRepository.loadChannel(channel)
        onDispose { if (NodeRepository.openChannelKey == channel.key) NodeRepository.openChannelKey = null }
    }
    val (today, zone) = rememberToday()
    val days = remember(messages, zone) { daysOf(messages, zone) }
    val header = if (earlier) 1 else 0
    // Follow the newest message, but not when older pages are added above.
    LaunchedEffect(messages.lastOrNull()?.messageId) {
        if (messages.isNotEmpty() && scrollTarget == null) listState.animateScrollToItem(header + days.position(messages.size - 1))
    }
    LaunchedEffect(scrollTarget, messages) {
        val (id, offset) = scrollTarget ?: return@LaunchedEffect
        val i = messages.indexOfFirst { it.messageId == id }
        if (i < 0) return@LaunchedEffect
        listState.scrollToItem(header + days.position(i), offset)
        scrollTarget = null
    }
    LaunchedEffect(highlighted) {
        if (highlighted != null) {
            delay(2000)
            highlighted = null
        }
    }
    fun showEarlier() {
        if (loadingEarlier) return
        // Keep the message at the top of the screen where it is.
        val top = listState.layoutInfo.visibleItemsInfo.firstOrNull { it.key is String }
        val anchor = (top?.key as? String) ?: messages.firstOrNull()?.messageId ?: return
        val offset = top?.offset?.let { -it } ?: 0
        loadingEarlier = true
        scope.launch {
            val added = withContext(Dispatchers.Default) { NodeRepository.loadEarlier(channel) }
            if (added > 0) scrollTarget = anchor to offset
            loadingEarlier = false
        }
    }
    // The day's label covers the top of the list.
    val belowLabel = with(LocalDensity.current) { 20.dp.roundToPx() }
    fun open(result: ChatMessage) {
        closeSearch()
        scope.launch {
            val inList = messages.any { it.messageId == result.messageId } ||
                withContext(Dispatchers.Default) { NodeRepository.jumpTo(channel, result.messageId) }
            if (inList) {
                scrollTarget = result.messageId to -belowLabel
                highlighted = result.messageId
            }
        }
    }

    val peerId = (channel as? Channel.Peer)?.peerId
    val peer = peerId?.let { peers[it] }
    // Calls reach up to 3 hops now: the core's can_call alone decides.
    val canCall = peer != null && peer.status.canCall
    val bluetooth = peer != null && peer.status.route == uniffi.terralink_core.RouteKind.BLUETOOTH
    val groupId = (channel as? Channel.Group)?.groupId
    val group = groupId?.let { groups[it] }
    // Left or removed (or gone from this device): the history stays, read-only.
    val groupLeft = groupId != null && (group == null || group.left)
    var showInfo by rememberSaveable(channel.key) { mutableStateOf(false) }
    if (showInfo && peerId != null) PeerInfoSheet(peerId) { showInfo = false }
    if (showInfo && groupId != null) GroupInfoSheet(groupId, onDeleted = onBack) { showInfo = false }

    // "Share my location" (Emergency Channel): the fix waits in a chip above the field until Send.
    val ctx = LocalContext.current
    var share by remember(channel.key) { mutableStateOf<Share>(Share.Idle) }
    var locating by remember(channel.key) { mutableStateOf<Job?>(null) }
    fun locate() {
        locating?.cancel()
        share = Share.Locating
        locating = scope.launch {
            share = when (val r = LocationFix.current(ctx)) {
                is LocationFix.Result.Fix -> Share.Ready(r.location)
                LocationFix.Result.Off -> Share.Failed("Location is off", Settings.ACTION_LOCATION_SOURCE_SETTINGS)
                LocationFix.Result.NoFix -> Share.Failed("Couldn't get a location fix: try outdoors", null)
                LocationFix.Result.NotAllowed -> Share.Failed("Location isn't allowed for TerraLink", Settings.ACTION_APPLICATION_DETAILS_SETTINGS)
            }
        }
    }
    val askLocation = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { granted ->
        if (granted.values.any { it }) locate()
        else share = Share.Failed("Location isn't allowed for TerraLink", Settings.ACTION_APPLICATION_DETAILS_SETTINGS)
    }
    fun shareLocation() {
        if (LocationFix.allowed(ctx)) locate() else askLocation.launch(LocationFix.permissions)
    }
    fun clearShare() {
        locating?.cancel()
        locating = null
        share = Share.Idle
    }

    fun send() {
        NodeRepository.send(channel, draft, (share as? Share.Ready)?.location)
        draft = ""
        clearShare()
    }

    // Voice messages (direct and group chats): tap the mic to record, then send or throw away.
    var recorder by remember(channel.key) { mutableStateOf<VoiceRecorder?>(null) }
    var elapsed by remember(channel.key) { mutableLongStateOf(0L) }
    fun startRecording() {
        if (call != null || recorder != null) return
        VoicePlayer.stop()
        val r = VoiceRecorder.start(ctx)
        if (r == null) {
            NodeRepository.reportError("Couldn't open the microphone")
            return
        }
        elapsed = 0L
        recorder = r
    }
    val askMic = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) startRecording() else NodeRepository.reportError("Microphone isn't allowed for TerraLink")
    }
    fun mic() {
        if (VoiceRecorder.allowed(ctx)) startRecording() else askMic.launch(Manifest.permission.RECORD_AUDIO)
    }
    fun cancelRecording() {
        recorder?.cancel()
        recorder = null
    }
    fun sendRecording() {
        val r = recorder ?: return
        recorder = null
        val pcm = r.finish()
        if (pcm.size * 1000L / VoiceFormat.RATE < VoiceFormat.MIN_MS) {
            Toast.makeText(ctx, "Too short to send", Toast.LENGTH_SHORT).show()
            return
        }
        NodeRepository.sendVoice(channel, pcm)
    }
    LaunchedEffect(recorder) {
        val r = recorder ?: return@LaunchedEffect
        while (true) {
            elapsed = r.elapsedMs
            // A minute at most: it sends by itself.
            if (r.full || elapsed >= VoiceFormat.MAX_MS) {
                sendRecording()
                break
            }
            delay(100)
        }
    }
    // A call takes the microphone.
    LaunchedEffect(call != null) { if (call != null) cancelRecording() }
    DisposableEffect(channel.key) { onDispose { recorder?.cancel() } }

    // Message menu actions: Info and Delete / Cancel sending.
    var infoId by remember(channel.key) { mutableStateOf<String?>(null) }
    var deleting by remember(channel.key) { mutableStateOf<ChatMessage?>(null) }
    var chatMenu by remember(channel.key) { mutableStateOf(false) }
    var deletingChat by remember(channel.key) { mutableStateOf(false) }
    infoId?.let { id ->
        val m = messages.firstOrNull { it.messageId == id }
        if (m == null) infoId = null else MessageInfoSheet(m) { infoId = null }
    }
    deleting?.let { m ->
        val cancel = m.isOutgoing && (m.status == DeliveryStatus.PENDING || m.status == DeliveryStatus.HELD)
        IosAlert(
            title = if (cancel) "Cancel sending?" else "Delete this message?",
            message = if (cancel) "If it's already in a mailbox on another device, it may still arrive."
            else "It's removed from this device only.",
            onDismiss = { deleting = null },
            actions = listOf(
                AlertAction(if (cancel) "Keep" else "Cancel") { deleting = null },
                AlertAction(if (cancel) "Cancel sending" else "Delete", bold = true, destructive = true) {
                    deleting = null
                    NodeRepository.deleteMessage(m.messageId)
                },
            ),
        )
    }
    if (deletingChat) {
        DeleteChatAlert(
            "Delete the Emergency Channel history?", "Every broadcast is removed from this device only.",
            onDismiss = { deletingChat = false },
        ) { NodeRepository.deleteChat(channel) }
    }

    Scaffold(
        containerColor = tl.bg,
        contentWindowInsets = WindowInsets(0),
        topBar = {
            Column {
                if (searching) SearchBar(query, onQuery = { query = it.take(100) }, onClose = ::closeSearch)
                else TopAppBar(
                    windowInsets = WindowInsets(0),
                    colors = TopAppBarDefaults.topAppBarColors(containerColor = tl.card),
                    navigationIcon = {
                        IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back", tint = tl.accent) }
                    },
                    title = {
                        Row(
                            Modifier.then(if (peerId != null || groupId != null) Modifier.clickable { showInfo = true } else Modifier),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            if (emergency) {
                                Icon(Icons.Filled.Warning, null, tint = tl.red, modifier = Modifier.size(30.dp))
                            } else if (groupId != null) {
                                GroupAvatar(if (group?.left == true) tl.secondary else tl.accent, Modifier.size(34.dp))
                            } else {
                                ProfileAvatar(NodeRepository.avatarOf(peerId!!), 34.dp, fraction = 20f / 24f)
                            }
                            Spacer(Modifier.width(10.dp))
                            Column {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Text(
                                        when {
                                            emergency -> "Emergency Channel"
                                            groupId != null -> group?.name?.ifBlank { null } ?: "Group"
                                            else -> NodeRepository.peerName(peerId!!)
                                        },
                                        fontSize = 17.sp, fontWeight = FontWeight.SemiBold, color = tl.text,
                                        maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                                    )
                                    if (peer != null) {
                                        Spacer(Modifier.width(6.dp))
                                        PeerBadge(peer)
                                        Spacer(Modifier.width(6.dp))
                                        BatteryIndicator(peer)
                                        Spacer(Modifier.width(4.dp))
                                        SoundIndicator(peer)
                                    }
                                }
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    if (!emergency && peer != null) {
                                        Icon(Icons.Filled.Lock, null, tint = tl.secondary, modifier = Modifier.size(11.dp))
                                        Spacer(Modifier.width(3.dp))
                                    }
                                    Text(
                                        when {
                                            emergency -> "Signed broadcast · relayed up to 5 hops"
                                            groupId != null -> if (groupLeft) "You're no longer in this group" else memberCountLabel(group!!.members.size)
                                            peer == null -> "Out of range · messages are queued"
                                            else -> chatSubtitle(peer)
                                        },
                                        fontSize = 12.sp, color = tl.secondary, maxLines = 1, overflow = TextOverflow.Ellipsis,
                                    )
                                }
                            }
                        }
                    },
                    actions = {
                        // The core searches 1:1 chats and the Emergency Channel only.
                        if (groupId == null) {
                            IconButton(onClick = { searching = true }) {
                                Icon(Icons.Filled.Search, "Search messages", tint = tl.accent)
                            }
                        }
                        // Calls and walkie-talkie live in the menu, offered while they can be placed.
                        val groupCalls = groupId != null && group != null && group.canCall && !groupLeft && call == null
                        val peerCalls = canCall && call == null
                        // Deleting a chat is on the person's or group's info page; the Emergency Channel has none.
                        if (emergency || groupCalls || peerCalls) Box {
                            IconButton(onClick = { chatMenu = true }) { Icon(Icons.Filled.MoreVert, "More", tint = tl.accent) }
                            IosMenu(
                                expanded = chatMenu,
                                onDismiss = { chatMenu = false },
                                items = buildList {
                                    if (groupCalls) {
                                        add(IosMenuItem("Call group", icon = Icons.Filled.Call) {
                                            NodeRepository.placeGroupCall(groupId!!, CallMode.FULL_DUPLEX)
                                        })
                                        add(IosMenuItem("Group walkie-talkie", icon = Icons.Filled.Sensors) {
                                            NodeRepository.placeGroupCall(groupId!!, CallMode.PUSH_TO_TALK)
                                        })
                                    }
                                    if (peerCalls) {
                                        add(IosMenuItem("Voice call", icon = Icons.Filled.Call) {
                                            NodeRepository.placeCall(peerId!!, CallMode.FULL_DUPLEX)
                                        })
                                        add(IosMenuItem("Walkie-talkie", icon = Icons.Filled.Sensors) {
                                            NodeRepository.placeCall(peerId!!, CallMode.PUSH_TO_TALK)
                                        })
                                    }
                                    if (emergency) {
                                        add(IosMenuItem("Delete chat", icon = Icons.Filled.Delete, destructive = true) { deletingChat = true })
                                    }
                                },
                            )
                        }
                    },
                )
                HorizontalDivider(thickness = 0.5.dp, color = tl.separator)
                if (peer != null && peer.slowRoute) LoraBanner() else if (bluetooth) BluetoothBanner(peer!!.status.canCall, peer.status.callHint)
                if (peerId != null) ChatTrustBanner(peerId)
                if (groupId != null) GroupBanner()
            }
        },
        bottomBar = {
            Surface(color = tl.card) {
                Column {
                    HorizontalDivider(thickness = 0.5.dp, color = tl.separator)
                    if (emergency && share != Share.Idle) LocationChip(share, onClear = ::clearShare)
                    if (groupLeft) {
                        Text(
                            "You're no longer in this group", color = tl.secondary, fontSize = 14.sp, textAlign = TextAlign.Center,
                            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 16.dp),
                        )
                    } else if (recorder != null) {
                        RecordingBar(elapsed, tint = tl.accent, onCancel = ::cancelRecording, onSend = ::sendRecording)
                    } else Composer(
                        text = draft,
                        onText = { draft = it.take(2000) },
                        placeholder = if (emergency) "Broadcast to everyone in range" else "Message",
                        tint = if (emergency) tl.red else tl.accent,
                        onSend = ::send,
                        canSendEmpty = share is Share.Ready,
                        // No voice messages on the Emergency Channel, nor during a call.
                        onMic = if (emergency) null else ::mic,
                        micEnabled = call == null,
                        leading = if (!emergency) null else {
                            {
                                IconButton(onClick = ::shareLocation, enabled = share !is Share.Locating, modifier = Modifier.size(32.dp)) {
                                    MapPinCircle(
                                        fill = if (share is Share.Locating) tl.card2 else tl.red,
                                        pin = if (share is Share.Locating) tl.secondary else Color.White,
                                        label = "Share my location",
                                        modifier = Modifier.size(24.dp),
                                    )
                                }
                            }
                        },
                    )
                }
            }
        },
    ) { pad ->
        val found = results
        if (searching && found != null) {
            SearchResults(found, query, emergency, Modifier.fillMaxSize().padding(pad), ::open)
        } else if (messages.isEmpty()) {
            Column(
                Modifier.fillMaxSize().padding(pad).padding(32.dp),
                verticalArrangement = Arrangement.Center,
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Icon(
                    when {
                        emergency -> Icons.Filled.Warning
                        groupId != null -> Icons.Filled.Groups
                        else -> Icons.Filled.Forum
                    },
                    null, tint = tl.secondary.copy(alpha = 0.5f), modifier = Modifier.size(48.dp),
                )
                Text(
                    when {
                        emergency -> "No broadcasts yet. Messages here reach every TerraLink device in the mesh."
                        groupId != null -> "No messages yet. Messages here reach every member in range."
                        else -> "No messages yet. Say hello!"
                    },
                    color = tl.secondary, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 12.dp),
                )
            }
        } else {
            LazyColumn(
                Modifier.fillMaxSize().padding(pad),
                state = listState,
                verticalArrangement = Arrangement.spacedBy(10.dp),
                contentPadding = PaddingValues(14.dp),
            ) {
                if (earlier) {
                    item(key = 0) {
                        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                            TextButton(onClick = ::showEarlier, enabled = !loadingEarlier) {
                                Text(if (loadingEarlier) "Loading…" else "Show earlier messages", color = tl.accent, fontSize = 14.sp)
                            }
                        }
                    }
                }
                for (day in days) {
                    // Stays at the top while its messages scroll under it.
                    stickyHeader(key = day.key, contentType = "day") { DayLabel(Dates.dayLabel(day.date, today)) }
                    items(day.messages, key = { it.messageId }) { m ->
                        val record = m.call
                        val lit = highlighted == m.messageId
                        if (record != null) {
                            // In a group the entry names the call's host.
                            val who = if (groupId != null) m.senderName
                            else peer?.displayName ?: peerId?.let(NodeRepository::peerName) ?: "Peer"
                            CallNotice(m, record, who, group = groupId != null, highlighted = lit)
                        } else {
                            Row(verticalAlignment = Alignment.Bottom) {
                                // In a group, the sender's avatar sits beside their bubble (never our own).
                                if (groupId != null && !m.isOutgoing) {
                                    val avatar = peers[m.senderId]?.avatar?.takeIf { it.toInt() != 0 }
                                        ?: known.firstOrNull { it.peerId == m.senderId }?.avatar ?: 0u
                                    ProfileAvatar(avatar, 34.dp) { InitialAvatar(m.senderName, 34.dp) }
                                    Spacer(Modifier.width(8.dp))
                                }
                                // Group messages count the members who have them (GroupMark).
                                Box(Modifier.weight(1f)) {
                                    MessageBubble(
                                        m, showSender = emergency || !m.isOutgoing, highlighted = lit, ticks = groupId == null,
                                        onInfo = { infoId = m.messageId }, onDelete = { deleting = m },
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/** The day and time zone now. They change at midnight, or when this phone's clock is changed, while the chat is open. */
@Composable
private fun rememberToday(): Pair<LocalDate, ZoneId> {
    var now by remember { mutableStateOf(ZoneId.systemDefault().let { LocalDate.now(it) to it }) }
    val owner = LocalLifecycleOwner.current
    LaunchedEffect(owner) {
        owner.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                now = ZoneId.systemDefault().let { LocalDate.now(it) to it }
                delay(60_000 - System.currentTimeMillis() % 60_000)
            }
        }
    }
    return now
}

/** "Today", "Yesterday" or the date, above the messages of that day. */
@Composable
private fun DayLabel(text: String) {
    Box(Modifier.fillMaxWidth().padding(vertical = 4.dp), contentAlignment = Alignment.Center) {
        Text(
            text, color = tl.secondary, fontSize = 11.sp, lineHeight = 14.sp, letterSpacing = 0.sp, fontWeight = FontWeight.Medium,
            // The page's own colour with an outline, so it doesn't look like a bubble.
            modifier = Modifier
                .background(tl.bg, RoundedCornerShape(50))
                .border(1.dp, tl.separator, RoundedCornerShape(50))
                .padding(horizontal = 8.dp, vertical = 2.dp)
                .semantics { heading() },
        )
    }
}

private val timeFmt: DateFormat = DateFormat.getTimeInstance(DateFormat.SHORT)

/** Replaces the top bar while searching this conversation. */
@Composable
private fun SearchBar(query: String, onQuery: (String) -> Unit, onClose: () -> Unit) {
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    Row(
        Modifier.fillMaxWidth().background(tl.card).padding(start = 4.dp, end = 12.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(onClick = onClose) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Close search", tint = tl.accent) }
        BasicTextField(
            value = query,
            onValueChange = onQuery,
            singleLine = true,
            textStyle = TextStyle(color = tl.text, fontSize = 17.sp),
            cursorBrush = SolidColor(tl.accent),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            keyboardActions = KeyboardActions(onSearch = {}),
            modifier = Modifier.weight(1f).focusRequester(focus),
            decorationBox = { inner ->
                Row(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(tl.bg)
                        .padding(horizontal = 10.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.Filled.Search, null, tint = tl.secondary, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(6.dp))
                    Box(Modifier.weight(1f)) {
                        if (query.isEmpty()) Text("Search this chat", color = tl.secondary, fontSize = 17.sp)
                        inner()
                    }
                    if (query.isNotEmpty()) {
                        Icon(
                            Icons.Filled.Close, "Clear", tint = tl.secondary,
                            modifier = Modifier.size(18.dp).clip(CircleShape).clickable { onQuery("") },
                        )
                    }
                }
            },
        )
    }
    HorizontalDivider(thickness = 0.5.dp, color = tl.separator)
}

@Composable
private fun SearchResults(
    results: List<ChatMessage>, query: String, emergency: Boolean, modifier: Modifier, onOpen: (ChatMessage) -> Unit,
) {
    if (results.isEmpty()) {
        Box(modifier.padding(32.dp), contentAlignment = Alignment.TopCenter) {
            Text("No messages match \u201c${query.trim()}\u201d.", color = tl.secondary, textAlign = TextAlign.Center)
        }
        return
    }
    LazyColumn(modifier) {
        item {
            Text(
                if (results.size == 1) "1 message" else "${results.size} messages",
                color = tl.secondary, fontSize = 13.sp, modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
            )
        }
        items(results, key = { it.messageId }) { m ->
            Column(Modifier.fillMaxWidth().clickable { onOpen(m) }.padding(horizontal = 16.dp, vertical = 10.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        if (m.isOutgoing) "You" else m.senderName, color = tl.text, fontSize = 14.sp,
                        fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis,
                    )
                    Text(PeerTelemetry.dateTime(m.timestampEpoch), color = tl.secondary, fontSize = 12.sp)
                }
                Text(
                    matchExcerpt(m.text, query.trim(), tl.accent), color = if (emergency) tl.text else tl.text.copy(alpha = 0.85f),
                    fontSize = 15.sp, maxLines = 3, overflow = TextOverflow.Ellipsis,
                )
            }
            HorizontalDivider(thickness = 0.5.dp, color = tl.separator, modifier = Modifier.padding(start = 16.dp))
        }
    }
}

/** The text around the first match, with every match in bold. */
private fun matchExcerpt(text: String, query: String, mark: Color): AnnotatedString {
    val first = text.indexOf(query, ignoreCase = true)
    // Long messages start a little before the match so it shows within three lines.
    val start = if (first > 60) text.lastIndexOf(' ', first - 40).let { if (it < 0) first - 40 else it + 1 } else 0
    val shown = (if (start > 0) "…" else "") + text.substring(start)
    return buildAnnotatedString {
        append(shown)
        if (query.isEmpty()) return@buildAnnotatedString
        var i = shown.indexOf(query, ignoreCase = true)
        while (i >= 0) {
            addStyle(SpanStyle(fontWeight = FontWeight.Bold, color = mark), i, i + query.length)
            i = shown.indexOf(query, i + query.length, ignoreCase = true)
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun MessageBubble(
    m: ChatMessage, showSender: Boolean, highlighted: Boolean = false, ticks: Boolean = true,
    onInfo: () -> Unit, onDelete: () -> Unit,
) {
    val mine = m.isOutgoing
    val ctx = androidx.compose.ui.platform.LocalContext.current
    val haptics = LocalHapticFeedback.current
    var menu by remember { mutableStateOf(false) }
    val linkColor = if (mine) tl.text else tl.accent
    // A shared location (the text's last line) shows as a card under the message.
    val located = remember(m.text) { splitLocation(m.text) }
    val linked = remember(located.body, linkColor) { linkify(located.body, linkColor) { openLink(ctx, it) } }
    // A search result flashes: the bubble lights up and fades back to its own colour.
    val fill by animateColorAsState(
        if (highlighted) tl.amber.copy(alpha = 0.55f)
        else if (mine) tl.accent.copy(alpha = 0.22f) else tl.secondary.copy(alpha = 0.16f),
        animationSpec = tween(if (highlighted) 200 else 900),
        label = "bubble",
    )
    val ring by animateColorAsState(
        if (highlighted) tl.amber else Color.Transparent,
        animationSpec = tween(if (highlighted) 200 else 900),
        label = "ring",
    )
    Column(Modifier.fillMaxWidth(), horizontalAlignment = if (mine) Alignment.End else Alignment.Start) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            modifier = Modifier.padding(horizontal = 4.dp, vertical = 2.dp),
        ) {
            val meta = buildList {
                if (showSender) add(if (mine) "You" else m.senderName)
                add(timeFmt.format(Date(m.timestampEpoch.toLong() * 1000)))
                if (!mine) add(if (m.hops.toInt() <= 1) "Direct" else "${m.hops} hops")
            }
            meta.forEachIndexed { i, s ->
                if (i > 0) Text("·", color = tl.secondary, fontSize = 11.sp)
                Text(s, color = tl.secondary, fontSize = 11.sp, fontWeight = if (i == 0 && showSender) FontWeight.SemiBold else FontWeight.Normal)
            }
            if (mine) m.receipts?.let { GroupMark(it) }
            // Without ticks only a failure shows.
            if (mine && (ticks || m.status == DeliveryStatus.FAILED)) StatusMark(m.status)
            if (mine && ticks && m.status == DeliveryStatus.HELD) Text(statusLabel(m.status), color = tl.secondary, fontSize = 11.sp)
        }
        // Long-press for the message menu (Retry for a failed message, Copy).
        Box {
            Box(
                Modifier.widthIn(max = 300.dp).clip(RoundedCornerShape(14.dp))
                    .background(fill)
                    .border(2.dp, ring, RoundedCornerShape(14.dp))
                    .combinedClickable(
                        onClick = {},
                        onLongClick = {
                            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                            menu = true
                        },
                        onLongClickLabel = "Message options",
                    )
                    .padding(horizontal = 12.dp, vertical = 8.dp),
            ) {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    m.voice?.let { VoiceClip(m.messageId, it, tl.accent) }
                    // Telegram's message size: 14 sp, without Material's wider letter and line spacing.
                    if (linked.text.isNotEmpty()) {
                        Text(linked.text, color = tl.text, fontSize = 14.sp, lineHeight = 17.sp, letterSpacing = 0.sp)
                    }
                    located.location?.let { LocationCard(it, if (mine) "My location" else m.senderName) }
                }
            }
            IosMenu(
                expanded = menu,
                onDismiss = { menu = false },
                items = buildList {
                    // A failed direct message goes back in the queue with a fresh set of attempts.
                    if (mine && m.status == DeliveryStatus.FAILED && m.recipientId != null) {
                        add(
                            IosMenuItem("Retry", icon = Icons.Filled.Refresh) {
                                menu = false
                                NodeRepository.retry(m.messageId)
                            },
                        )
                    }
                    if (m.voice == null) {
                        add(
                            IosMenuItem("Copy", icon = Icons.Filled.ContentCopy) {
                                menu = false
                                copyToClipboard(ctx, m.text)
                            },
                        )
                    }
                    // One entry per link (up to 3), e.g. "Copy Phone Number" with the number underneath.
                    linked.links.distinctBy { it.uri }.take(3).forEach { link ->
                        add(
                            IosMenuItem(link.kind.copyLabel, subtitle = link.value, icon = Icons.Filled.ContentCopy) {
                                menu = false
                                copyToClipboard(ctx, link.value)
                            },
                        )
                    }
                    add(IosMenuItem("Info", icon = Icons.Filled.Info, onClick = onInfo))
                    // A message still waiting to go out (or kept in a mailbox) is cancelled by deleting it.
                    val cancel = mine && (m.status == DeliveryStatus.PENDING || m.status == DeliveryStatus.HELD)
                    add(IosMenuItem(if (cancel) "Cancel sending" else "Delete", icon = Icons.Filled.Delete, destructive = true, onClick = onDelete))
                },
            )
        }
    }
}

/** Also for Quick Share. */
internal fun copyToClipboard(ctx: android.content.Context, text: String) {
    ctx.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(ClipData.newPlainText("TerraLink message", text))
    // Android 13+ shows its own "Copied" confirmation.
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) Toast.makeText(ctx, "Copied", Toast.LENGTH_SHORT).show()
}

/** Centered system-style row for a call event (completed, declined, missed …). */
@Composable
private fun CallNotice(m: ChatMessage, c: CallRecord, peerName: String, group: Boolean = false, highlighted: Boolean = false) {
    val ptt = c.mode == CallMode.PUSH_TO_TALK
    val kind = when {
        group && ptt -> "group walkie-talkie"
        group -> "group call"
        ptt -> "walkie-talkie call"
        else -> "voice call"
    }
    val out = m.isOutgoing
    val (icon, text, alert) = when (c.outcome) {
        CallOutcome.COMPLETED -> Triple(
            if (ptt) Icons.Filled.Sensors else if (out) Icons.AutoMirrored.Filled.CallMade else Icons.AutoMirrored.Filled.CallReceived,
            "${if (group || !ptt) kind.replaceFirstChar { it.uppercase() } else "Walkie-talkie"} · ${formatDuration(c.durationSecs.toInt())}",
            false,
        )
        CallOutcome.DECLINED -> Triple(
            Icons.Filled.CallEnd,
            when {
                !out -> "You declined a $kind"
                group -> "Your $kind was declined"
                else -> "$peerName declined your $kind"
            },
            out,
        )
        CallOutcome.MISSED -> Triple(Icons.Filled.PhoneMissed, if (group) "Missed $kind from $peerName" else "Missed $kind", true)
        CallOutcome.NO_ANSWER -> Triple(
            Icons.AutoMirrored.Filled.CallMissedOutgoing,
            if (group) "No one answered the $kind" else "$peerName didn't answer",
            true,
        )
        CallOutcome.CANCELLED -> Triple(Icons.Filled.CallEnd, "Cancelled $kind", false)
        CallOutcome.FAILED -> Triple(Icons.Filled.PhoneDisabled, "${kind.replaceFirstChar { it.uppercase() }} failed", true)
    }
    val tint = if (alert) tl.red else tl.secondary
    val fill by animateColorAsState(
        if (highlighted) tl.amber.copy(alpha = 0.55f) else tl.secondary.copy(alpha = 0.12f),
        animationSpec = tween(if (highlighted) 200 else 900),
        label = "notice",
    )
    Box(Modifier.fillMaxWidth().padding(horizontal = 16.dp), contentAlignment = Alignment.Center) {
        Row(
            // A fixed radius: a pill on one line, a rounded box (not an oval) when the text wraps.
            Modifier.clip(RoundedCornerShape(15.dp)).background(fill)
                .padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(icon, null, tint = tint, modifier = Modifier.size(15.dp))
            // The text wraps when it's long; the time keeps its width and stays on one line.
            Text(
                text, color = if (alert) tl.red else tl.text, fontSize = 13.sp, fontWeight = FontWeight.Medium,
                modifier = Modifier.weight(1f, fill = false),
            )
            Text(
                timeFmt.format(Date(m.timestampEpoch.toLong() * 1000)), color = tl.secondary, fontSize = 12.sp,
                maxLines = 1, softWrap = false,
            )
        }
    }
}

private fun formatDuration(secs: Int): String =
    if (secs >= 3600) "%d:%02d:%02d".format(secs / 3600, secs / 60 % 60, secs % 60)
    else "%02d:%02d".format(secs / 60, secs % 60)

/** iOS Messages-style composer: rounded field that grows upward, send button pinned bottom-right. */
@Composable
private fun Composer(
    text: String, onText: (String) -> Unit, placeholder: String, tint: Color, onSend: () -> Unit,
    canSendEmpty: Boolean = false, leading: (@Composable () -> Unit)? = null,
    onMic: (() -> Unit)? = null, micEnabled: Boolean = true,
) {
    val canSend = text.isNotBlank() || canSendEmpty
    // An empty field offers the mic instead of Send.
    val showMic = onMic != null && !canSend
    BasicTextField(
        value = text,
        onValueChange = onText,
        maxLines = 6,
        textStyle = TextStyle(color = tl.text, fontSize = 17.sp, lineHeight = 22.sp),
        cursorBrush = SolidColor(tint),
        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
        decorationBox = { inner ->
            Row(
                Modifier.fillMaxWidth()
                    .clip(RoundedCornerShape(18.dp))
                    .background(tl.bg)
                    .border(0.5.dp, tl.separator, RoundedCornerShape(18.dp))
                    .padding(start = if (leading != null) 4.dp else 14.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                verticalAlignment = Alignment.Bottom,
            ) {
                if (leading != null) {
                    leading()
                    Spacer(Modifier.width(4.dp))
                }
                Box(Modifier.weight(1f).padding(vertical = 5.dp)) {
                    if (text.isEmpty()) Text(placeholder, color = tl.secondary, fontSize = 17.sp, lineHeight = 22.sp)
                    inner()
                }
                Spacer(Modifier.width(6.dp))
                if (showMic) {
                    Box(
                        Modifier.size(32.dp).clip(CircleShape).clickable(enabled = micEnabled, onClick = onMic!!),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            Icons.Filled.Mic, if (micEnabled) "Record a voice message" else "Voice messages are off during a call",
                            tint = if (micEnabled) tint else tl.secondary.copy(alpha = 0.4f),
                            modifier = Modifier.size(24.dp),
                        )
                    }
                } else {
                    Box(
                        Modifier.size(32.dp).clip(CircleShape)
                            .background(if (canSend) tint else tl.card2)
                            .clickable(enabled = canSend, onClick = onSend),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            Icons.Filled.ArrowUpward, "Send",
                            tint = if (canSend) Color.White else tl.secondary,
                            modifier = Modifier.size(20.dp),
                        )
                    }
                }
            }
        },
    )
}

/** Replaces the composer while recording: trash, a red dot and the time so far, and Send. */
@Composable
private fun RecordingBar(elapsedMs: Long, tint: Color, onCancel: () -> Unit, onSend: () -> Unit) {
    val secs = elapsedMs / 1000
    // The dot blinks once a second.
    val dotOn = (elapsedMs / 500) % 2 == 0L
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp)
            .clip(RoundedCornerShape(18.dp))
            .background(tl.bg)
            .border(0.5.dp, tl.separator, RoundedCornerShape(18.dp))
            .padding(start = 4.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            Modifier.size(32.dp).clip(CircleShape).clickable(onClickLabel = "Cancel recording", onClick = onCancel),
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.Filled.Delete, "Cancel recording", tint = tl.red, modifier = Modifier.size(22.dp))
        }
        Spacer(Modifier.width(8.dp))
        Box(Modifier.size(10.dp).clip(CircleShape).background(if (dotOn) tl.red else tl.red.copy(alpha = 0.25f)))
        Spacer(Modifier.width(8.dp))
        Text(
            "%d:%02d".format(secs / 60, secs % 60), color = tl.text, fontSize = 17.sp,
            fontFamily = FontFamily.Monospace,
        )
        Spacer(Modifier.width(8.dp))
        Text("Recording…", color = tl.secondary, fontSize = 15.sp, modifier = Modifier.weight(1f), maxLines = 1)
        Box(
            Modifier.size(32.dp).clip(CircleShape).background(tint).clickable(onClick = onSend),
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.Filled.ArrowUpward, "Send voice message", tint = Color.White, modifier = Modifier.size(20.dp))
        }
    }
}

/** A voice message: play/pause, its waveform (played part in [tint]) and the time (what's left while playing). */
@Composable
private fun VoiceClip(messageId: String, voice: VoiceInfo, tint: Color) {
    val playback by VoicePlayer.state.collectAsStateWithLifecycle()
    val active = playback?.takeIf { it.messageId == messageId }
    val total = voice.durationMs.toLong()
    val duration = active?.durationMs?.takeIf { it > 0 } ?: total
    val progress = if (active != null && duration > 0) active.positionMs.toFloat() / duration else 0f
    val loading = active != null && active.durationMs == 0L
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Box(
            Modifier.size(34.dp).clip(CircleShape).background(tint)
                .clickable {
                    VoicePlayer.toggle(messageId) { NodeRepository.reportError("Couldn't play the voice message") }
                },
            contentAlignment = Alignment.Center,
        ) {
            if (loading) {
                CircularProgressIndicator(Modifier.size(16.dp), color = Color.White, strokeWidth = 2.dp)
            } else {
                Icon(
                    if (active?.playing == true) Icons.Filled.Pause else Icons.Filled.PlayArrow,
                    if (active?.playing == true) "Pause" else "Play voice message",
                    tint = Color.White, modifier = Modifier.size(22.dp),
                )
            }
        }
        Waveform(voice.waveform, progress, tint, tl.secondary.copy(alpha = 0.45f), Modifier.width(150.dp).height(30.dp))
        Text(
            clipDuration(if (active != null) duration - active.positionMs else total),
            color = tl.secondary, fontSize = 13.sp, maxLines = 1,
        )
    }
}

/** The clip's bars (0–255 each), lit up to [progress] (0–1). */
@Composable
private fun Waveform(bars: ByteArray, progress: Float, lit: Color, dim: Color, modifier: Modifier) {
    Canvas(modifier) {
        val n = if (bars.isEmpty()) 40 else bars.size
        val gap = 2.dp.toPx()
        val w = ((size.width - gap * (n - 1)) / n).coerceAtLeast(1f)
        for (i in 0 until n) {
            val v = (bars.getOrNull(i)?.toInt() ?: 0) and 0xFF
            val h = (size.height * v / 255f).coerceAtLeast(w)
            drawRoundRect(
                if ((i + 0.5f) / n <= progress) lit else dim,
                topLeft = androidx.compose.ui.geometry.Offset(i * (w + gap), (size.height - h) / 2),
                size = Size(w, h),
                cornerRadius = CornerRadius(w / 2),
            )
        }
    }
}

private sealed interface Share {
    data object Idle : Share
    data object Locating : Share
    data class Ready(val location: Location) : Share
    /** [settings] is the Settings screen that can fix it, if any. */
    data class Failed(val message: String, val settings: String?) : Share
}

private fun coordinates(lat: Double, lon: Double) = "%.5f, %.5f".format(Locale.US, lat, lon)

/** Above the Emergency composer: finding a fix, the fix to be sent, or why there is none. */
@Composable
private fun LocationChip(share: Share, onClear: () -> Unit) {
    val ctx = LocalContext.current
    Row(
        Modifier.fillMaxWidth().padding(start = 12.dp, end = 4.dp, top = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        when (share) {
            Share.Locating -> CircularProgressIndicator(Modifier.size(16.dp), color = tl.red, strokeWidth = 2.dp)
            else -> Icon(Icons.Filled.LocationOn, null, tint = if (share is Share.Failed) tl.secondary else tl.red, modifier = Modifier.size(18.dp))
        }
        Text(
            when (share) {
                Share.Locating -> "Getting your location…"
                is Share.Ready -> coordinates(share.location.latitude, share.location.longitude) +
                    if (share.location.hasAccuracy()) " · ±${share.location.accuracy.toInt()} m" else ""
                is Share.Failed -> share.message
                Share.Idle -> ""
            },
            color = if (share is Share.Failed) tl.red else tl.text,
            fontSize = 14.sp,
            fontFamily = if (share is Share.Ready) FontFamily.Monospace else FontFamily.Default,
            modifier = Modifier.weight(1f),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        if (share is Share.Failed && share.settings != null) {
            TextButton(onClick = {
                val intent = Intent(share.settings).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                if (share.settings == Settings.ACTION_APPLICATION_DETAILS_SETTINGS) intent.data = Uri.fromParts("package", ctx.packageName, null)
                runCatching { ctx.startActivity(intent) }
            }) { Text("Settings", color = tl.accent, fontSize = 14.sp) }
        }
        IconButton(onClick = onClear, modifier = Modifier.size(32.dp)) {
            Icon(Icons.Filled.Close, if (share is Share.Locating) "Cancel" else "Remove location", tint = tl.secondary, modifier = Modifier.size(18.dp))
        }
    }
}

/** A shared location in a message: coordinates, accuracy, how far from you, and ways to use it. */
@Composable
fun LocationCard(loc: SharedLocation, label: String) {
    val ctx = LocalContext.current
    // Only from a fix the phone already has (no prompt, no waiting).
    val fromYou = remember(loc) { LocationFix.recent(ctx)?.let { locationFromYou(it.latitude, it.longitude, loc) } }
    val coords = coordinates(loc.latitude, loc.longitude)
    Column(Modifier.clip(RoundedCornerShape(10.dp)).background(tl.bg.copy(alpha = 0.6f)).padding(start = 10.dp, end = 4.dp, top = 8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(Icons.Filled.LocationOn, null, tint = tl.red, modifier = Modifier.size(20.dp))
            Column {
                Text(coords, color = tl.text, fontSize = 14.sp, fontFamily = FontFamily.Monospace)
                val detail = listOfNotNull(loc.accuracyM?.let { "±$it m" }, fromYou).joinToString(" · ")
                if (detail.isNotEmpty()) Text(detail, color = tl.secondary, fontSize = 12.sp)
            }
        }
        Row {
            TextButton(onClick = {
                openLink(ctx, "geo:${loc.latitude},${loc.longitude}?q=${loc.latitude},${loc.longitude}(${Uri.encode(label)})")
            }) {
                Icon(Icons.Filled.Map, null, tint = tl.accent, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(4.dp))
                Text("Open in Maps", color = tl.accent, fontSize = 13.sp)
            }
            TextButton(onClick = { copyToClipboard(ctx, coords) }) {
                Icon(Icons.Filled.ContentCopy, null, tint = tl.accent, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(4.dp))
                Text("Copy", color = tl.accent, fontSize = 13.sp)
            }
        }
    }
}

/**
 * The Mac's "mappin.circle.fill": a round-headed map pin (with a small hole up and to the left)
 * on a thin, slightly tapering needle, inside a filled circle. Proportions follow the SF Symbol.
 */
@Composable
private fun MapPinCircle(fill: Color, pin: Color, label: String, modifier: Modifier = Modifier) {
    androidx.compose.foundation.Canvas(modifier.semantics { contentDescription = label }) {
        val d = size.minDimension
        val c = center
        drawCircle(fill, radius = d / 2, center = c)
        // Needle: straight from the head's centre, narrowing only near its rounded tip.
        val top = c.y - 0.19f * d
        val half = 0.0325f * d
        val narrowFrom = c.y + 0.22f * d
        val tipR = 0.022f * d
        val tipY = c.y + 0.318f * d - tipR
        val needle = androidx.compose.ui.graphics.Path().apply {
            moveTo(c.x - half, top)
            lineTo(c.x + half, top)
            lineTo(c.x + half, narrowFrom)
            lineTo(c.x + tipR, tipY)
            lineTo(c.x - tipR, tipY)
            lineTo(c.x - half, narrowFrom)
            close()
        }
        drawPath(needle, pin)
        drawCircle(pin, radius = tipR, center = androidx.compose.ui.geometry.Offset(c.x, tipY))
        // Head, and the hole in it.
        drawCircle(pin, radius = 0.115f * d, center = androidx.compose.ui.geometry.Offset(c.x, c.y - 0.1875f * d))
        drawCircle(fill, radius = 0.032f * d, center = androidx.compose.ui.geometry.Offset(c.x - 0.0475f * d, c.y - 0.2175f * d))
    }
}
