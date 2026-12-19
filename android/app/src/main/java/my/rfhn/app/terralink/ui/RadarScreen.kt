package my.rfhn.app.terralink.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.material.icons.filled.Bluetooth
import androidx.compose.material.icons.filled.CellTower
import androidx.compose.material.icons.filled.Shield
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.filled.List
import androidx.compose.foundation.selection.selectable
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.platform.LocalContext
import android.content.Context
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.ChatBubble
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Eco
import androidx.compose.material.icons.filled.GroupAdd
import androidx.compose.material.icons.filled.Groups
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Sensors
import androidx.compose.material.icons.filled.Smartphone
import androidx.compose.material.icons.filled.Sos
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material.icons.filled.Wifi
import androidx.compose.material.icons.filled.WifiTethering
import androidx.compose.material.icons.filled.StopCircle
import androidx.compose.material.icons.filled.SwapVert
import androidx.compose.material.icons.outlined.AddCircleOutline
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import kotlinx.coroutines.delay
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import my.rfhn.app.terralink.core.BeaconMode
import my.rfhn.app.terralink.core.Channel
import my.rfhn.app.terralink.core.AlertCenter
import my.rfhn.app.terralink.core.NodeRepository
import my.rfhn.app.terralink.core.PowerPolicy
import my.rfhn.app.terralink.net.P2pRole
import my.rfhn.app.terralink.quickshare.QuickShareModel
import uniffi.terralink_core.CallMode
import uniffi.terralink_core.GroupInfo
import uniffi.terralink_core.PeerInfo
import uniffi.terralink_core.RouteKind

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun RadarScreen(onOpen: (Channel) -> Unit, onSettings: () -> Unit, onQuickShare: () -> Unit, onSos: () -> Unit) {
    val peers by NodeRepository.peers.collectAsStateWithLifecycle()
    val unread by NodeRepository.unread.collectAsStateWithLifecycle()
    val conn by NodeRepository.connectivity.collectAsStateWithLifecycle()
    val identity by NodeRepository.identity.collectAsStateWithLifecycle()
    val call by NodeRepository.call.collectAsStateWithLifecycle()
    val groups by NodeRepository.groups.collectAsStateWithLifecycle()
    val messages by NodeRepository.messages.collectAsStateWithLifecycle()
    var showAdd by remember { mutableStateOf(false) }
    var showNewGroup by remember { mutableStateOf(false) }
    val prefs = LocalContext.current.getSharedPreferences("terralink", Context.MODE_PRIVATE)
    var showMap by remember { mutableStateOf(prefs.getBoolean(MAP_PREF, false)) }

    val sorted = peers.values.sortedWith(compareBy<PeerInfo>({ it.hopCount.toInt() }, { it.displayName.lowercase() }))
    // Most recent conversation first.
    val groupList = groups.values.sortedWith(
        compareByDescending<GroupInfo> { messages[Channel.Group(it.groupId).key]?.lastOrNull()?.timestampEpoch ?: 0uL }
            .thenBy { it.name.lowercase() },
    )

    Scaffold(
        containerColor = tl.bg,
        contentWindowInsets = WindowInsets(0),
        topBar = {
            TopAppBar(
                windowInsets = WindowInsets(0),
                colors = TopAppBarDefaults.topAppBarColors(containerColor = tl.bg),
                title = {
                    Column {
                        AppTitle(24.sp)
                        ConnectivityBadge(conn)
                    }
                },
                actions = {
                    BeaconMenu()
                    IconButton(onClick = onSettings) { Icon(Icons.Outlined.Settings, "Settings", tint = tl.accent) }
                },
            )
        },
        bottomBar = {
            IdentityBar(
                name = identity?.displayName ?: "",
                peerId = identity?.peerId ?: "",
                port = identity?.listenPort?.toInt() ?: 0,
                onProfile = onSettings,
                onAddPeer = { showAdd = true },
            )
        },
    ) { pad ->
        LazyColumn(Modifier.fillMaxSize().padding(pad)) {
            item { UpdateBanner() }
            item { BatteryBanner() }
            item {
                SectionHeader("Pinned")
                GroupCard {
                    ListRow(
                        icon = Icons.Filled.Warning, tint = tl.red,
                        title = "Emergency Broadcast", subtitle = "All reachable nodes",
                        onClick = { onOpen(Channel.Emergency) },
                    ) {
                        UnreadBadge(unread[Channel.Emergency.key] ?: 0, tl.red)
                        Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = tl.secondary)
                    }
                    RowDivider()
                    val sos by AlertCenter.sos.collectAsStateWithLifecycle()
                    ListRow(
                        icon = Icons.Filled.Sos, tint = tl.red,
                        title = "SOS", titleColor = if (sos != null) tl.red else tl.text,
                        subtitle = if (sos != null) "Active: tap to see who answered" else "Siren on the devices of people you trust",
                        onClick = onSos,
                    ) { Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = tl.secondary) }
                    RowDivider()
                    val share by QuickShareModel.state.collectAsStateWithLifecycle()
                    ListRow(
                        icon = Icons.Filled.SwapVert, tint = tl.accent,
                        title = "Quick Share",
                        subtitle = when {
                            share.busy -> "Sharing…"
                            share.receivingUntil != null -> "Visible to nearby devices"
                            else -> "Files and text, to and from nearby devices"
                        },
                        onClick = onQuickShare,
                    ) { Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = tl.secondary) }
                }
            }
            item {
                SectionHeader("Groups")
                GroupCard {
                    groupList.forEach { g ->
                        val channel = Channel.Group(g.groupId)
                        ListRow(
                            icon = Icons.Filled.Groups, tint = if (g.left) tl.secondary else tl.accent,
                            title = g.name.ifBlank { "Group" },
                            subtitle = groupPreview(g, messages[channel.key]?.lastOrNull()), subtitleLines = 1,
                            onClick = { onOpen(channel) },
                        ) {
                            UnreadBadge(unread[channel.key] ?: 0)
                            Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = tl.secondary)
                        }
                        RowDivider()
                    }
                    ListRow(
                        icon = Icons.Filled.GroupAdd, tint = tl.accent, title = "New group", titleColor = tl.accent,
                        onClick = { showNewGroup = true },
                    )
                }
            }
            item {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.weight(1f)) { SectionHeader("Nearby (${peers.size})") }
                    NearbyViewToggle(showMap, Modifier.padding(end = 24.dp, top = 14.dp)) {
                        showMap = it
                        prefs.edit().putBoolean(MAP_PREF, it).apply()
                    }
                }
                if (showMap) {
                    GroupCard {
                        MeshMap(peers.values, unread, onOpen = { onOpen(Channel.Peer(it)) }, Modifier.padding(6.dp))
                    }
                    SectionFooter("Dotted lines show the route messages take. Tap a peer to chat.")
                } else GroupCard {
                    if (sorted.isEmpty()) {
                        Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                            CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = tl.secondary)
                            Spacer(Modifier.width(14.dp))
                            Column {
                                Text("Scanning…", color = tl.text)
                                Text(
                                    "Peers on the same Wi-Fi, hotspot or Wi-Fi Direct group appear automatically.",
                                    color = tl.secondary, fontSize = 12.sp,
                                )
                            }
                        }
                    }
                    sorted.forEachIndexed { i, p ->
                        if (i > 0) RowDivider()
                        PeerRow(p, unread[p.peerId] ?: 0, inCall = call != null, onMessage = { onOpen(Channel.Peer(p.peerId)) })
                    }
                }
            }
            item {
                SectionHeader("Wi-Fi Direct")
                WifiDirectCard()
            }
            item { KnownDevicesSection { onOpen(Channel.Peer(it)) } }
            item { Spacer(Modifier.height(24.dp)) }
        }
    }

    if (showAdd) AddPeerDialog { showAdd = false }
    if (showNewGroup) {
        NewGroupSheet(
            onDismiss = { showNewGroup = false },
            onCreated = {
                showNewGroup = false
                onOpen(Channel.Group(it))
            },
        )
    }
}

private const val MAP_PREF = "nearby_map"

/** List / map switch for the Nearby section. */
@Composable
private fun NearbyViewToggle(showMap: Boolean, modifier: Modifier = Modifier, onChange: (Boolean) -> Unit) {
    Row(modifier.clip(RoundedCornerShape(50)).background(tl.card2).padding(2.dp)) {
        listOf(false to Icons.AutoMirrored.Filled.List, true to MeshIcon).forEach { (map, icon) ->
            val selected = map == showMap
            Box(
                Modifier.clip(RoundedCornerShape(50))
                    .background(if (selected) tl.card else Color.Transparent)
                    .selectable(selected = selected, role = Role.Tab) { onChange(map) }
                    .padding(horizontal = 12.dp, vertical = 4.dp),
            ) {
                Icon(icon, if (map) "Map view" else "List view", tint = if (selected) tl.accent else tl.secondary, modifier = Modifier.size(18.dp))
            }
        }
    }
}

@Composable
fun ListRow(
    icon: ImageVector,
    tint: androidx.compose.ui.graphics.Color,
    title: String,
    subtitle: String? = null,
    subtitleLines: Int = 2,
    titleColor: androidx.compose.ui.graphics.Color = tl.text,
    onClick: (() -> Unit)? = null,
    trailing: @Composable () -> Unit = {},
) {
    Row(
        Modifier.fillMaxWidth()
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .padding(start = 14.dp, end = 10.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconTile(icon, tint)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(title, color = titleColor, fontSize = 16.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (subtitle != null) Text(subtitle, color = tl.secondary, fontSize = 13.sp, maxLines = subtitleLines, overflow = TextOverflow.Ellipsis)
        }
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) { trailing() }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun PeerRow(p: PeerInfo, unread: Int, inCall: Boolean, onMessage: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    var trustMenu by remember { mutableStateOf(false) }
    var confirmBlock by remember { mutableStateOf(false) }
    if (confirmBlock) BlockConfirm(p.peerId) { confirmBlock = false }
    val known by NodeRepository.known.collectAsStateWithLifecycle()
    val k = known.firstOrNull { it.peerId == p.peerId }
    Box {
        IosMenu(
            expanded = trustMenu,
            onDismiss = { trustMenu = false },
            items = trustMenuItems(p.peerId, k?.isTrusted == true, false) { confirmBlock = true },
        )
        Row(
            Modifier.fillMaxWidth()
                .combinedClickable(onClick = onMessage, onLongClick = { trustMenu = true })
                .padding(start = 14.dp, top = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            val routeIcon = when (p.status.route) {
                RouteKind.BLUETOOTH -> Icons.Filled.Bluetooth
                RouteKind.LORA -> Icons.Filled.CellTower
                RouteKind.WIFI -> Icons.Filled.Sensors
                RouteKind.MESH, RouteKind.MESH_LORA -> MeshIcon
            }
            val routeTint = PeerTelemetry.routeColor(p.status.route)
            // With a profile icon, the route shows as a small badge on it.
            PeerTile(p.avatar, routeIcon, routeTint) { IconTile(routeIcon, routeTint) }
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        p.displayName, color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold,
                        maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                    )
                    if (k?.isTrusted == true) {
                        Spacer(Modifier.width(4.dp))
                        Icon(Icons.Filled.Shield, "Trusted", tint = tl.green, modifier = Modifier.size(14.dp))
                    }
                    Spacer(Modifier.width(6.dp))
                    HopCount(p)
                    Spacer(Modifier.width(6.dp))
                    SignalBars(p.signalBars.toInt())
                    if (k?.hasRequest == true && !k.isTrusted) {
                        Spacer(Modifier.width(4.dp))
                        Capsule("Request", tl.accent, tl.accent.copy(alpha = 0.16f))
                    }
                    Spacer(Modifier.width(6.dp))
                    BatteryIndicator(p)
                    Spacer(Modifier.width(4.dp))
                    SoundIndicator(p)
                }
                Text(
                    p.status.subtitle,
                    color = tl.secondary, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
            IconButton(onClick = onMessage) { IconWithCount(Icons.Filled.ChatBubble, "Message", tl.accent, unread) }
            Box {
                val enabled = p.status.canCall && !inCall
                val label = p.status.callHint
                IconButton(onClick = { menu = true }, enabled = enabled) {
                    Icon(Icons.Filled.Call, label, tint = if (enabled) tl.accent else tl.secondary.copy(alpha = 0.4f))
                }
                IosMenu(
                    expanded = menu,
                    onDismiss = { menu = false },
                    items = listOf(
                        IosMenuItem("Voice call", "Full duplex", Icons.Filled.Call) {
                            NodeRepository.placeCall(p.peerId, CallMode.FULL_DUPLEX)
                        },
                        IosMenuItem("Walkie-talkie", "Push-to-talk", Icons.Filled.Sensors) {
                            NodeRepository.placeCall(p.peerId, CallMode.PUSH_TO_TALK)
                        },
                    ),
                )
            }
        }
    }
}

@Composable
private fun BeaconMenu() {
    val mode by NodeRepository.beaconMode.collectAsStateWithLifecycle()
    val inUse by NodeRepository.effectiveMode.collectAsStateWithLifecycle()
    // Emergency was chosen, but the battery is low.
    val paused = inUse != mode
    var open by remember { mutableStateOf(false) }
    Box {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (paused) Text("Eco · low battery", color = tl.secondary, fontSize = 12.sp)
            IconButton(onClick = { open = true }) {
                Icon(
                    if (inUse == BeaconMode.EMERGENCY) Icons.Filled.Bolt else Icons.Filled.Eco,
                    "Discovery beacon: ${inUse.label}",
                    tint = if (inUse == BeaconMode.EMERGENCY) tl.orange else tl.green,
                )
            }
        }
        IosMenu(
            expanded = open,
            onDismiss = { open = false },
            items = BeaconMode.entries.map { m ->
                val emergency = m == BeaconMode.EMERGENCY
                IosMenuItem(
                    title = m.label,
                    subtitle = when {
                        emergency && paused -> "Back at ${PowerPolicy.RECOVERED_PERCENT}% or when charging"
                        emergency -> "Always reachable"
                        else -> "Saves battery"
                    },
                    icon = if (emergency) Icons.Filled.Bolt else Icons.Filled.Eco,
                    iconTint = if (emergency) tl.orange else tl.green,
                    checked = m == mode,
                ) { NodeRepository.setBeaconMode(m) }
            },
        )
    }
}

@Composable
private fun WifiDirectCard() {
    val p2p by NodeRepository.wifiDirect.state.collectAsStateWithLifecycle()
    GroupCard {
        if (!p2p.supported) {
            ListRow(Icons.Filled.WifiTethering, tl.secondary, "Not supported on this device")
            return@GroupCard
        }
        when (p2p.role) {
            P2pRole.HOST -> {
                ListRow(Icons.Filled.WifiTethering, tl.green, "Hosting a group", "Phones and Macs join it from their Wi-Fi menu")
                RowDivider()
                ValueRow("Network", p2p.networkName ?: "…")
                RowDivider()
                ValueRow("Password", p2p.passphrase ?: "…")
                RowDivider()
                ListRow(Icons.Filled.Close, tl.red, "Stop hosting", titleColor = tl.red, onClick = { NodeRepository.wifiDirect.leave() })
            }
            P2pRole.CLIENT -> {
                ListRow(Icons.Filled.Wifi, tl.green, "Joined ${p2p.networkName ?: "group"}", "Group owner ${p2p.ownerAddress ?: ""}")
                RowDivider()
                ListRow(Icons.Filled.Close, tl.red, "Leave group", titleColor = tl.red, onClick = { NodeRepository.wifiDirect.leave() })
            }
            P2pRole.NONE -> {
                ListRow(
                    Icons.Filled.WifiTethering, tl.accent, "Host a group", "Create an off-grid network others can join",
                    onClick = { NodeRepository.wifiDirect.host() },
                )
                RowDivider()
                ListRow(
                    Icons.Filled.Search, tl.accent, if (p2p.discovering) "Searching…" else "Find hosts",
                    if (p2p.discovering) "Looking for nearby hosts" else "Join another phone's Wi-Fi Direct group",
                    onClick = {
                        if (p2p.discovering) NodeRepository.wifiDirect.stopDiscovery() else NodeRepository.wifiDirect.discover()
                    },
                ) {
                    if (p2p.discovering) {
                        CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = tl.secondary)
                        Icon(Icons.Filled.StopCircle, "Stop searching", tint = tl.red, modifier = Modifier.size(28.dp))
                    }
                }
                p2p.devices.forEach { d ->
                    RowDivider()
                    ListRow(
                        Icons.Filled.Smartphone, tl.secondary, d.deviceName.ifBlank { d.deviceAddress },
                        if (d.isGroupOwner) "Hosting a group" else null,
                        onClick = { NodeRepository.wifiDirect.connect(d) },
                    ) { Text("Join", color = tl.accent, fontWeight = FontWeight.SemiBold) }
                }
            }
        }
    }
    p2p.message?.let { SectionFooter(it, tl.orange) }
}

@Composable
private fun ValueRow(title: String, value: String) {
    Row(Modifier.fillMaxWidth().padding(start = 62.dp, end = 16.dp, top = 10.dp, bottom = 10.dp)) {
        Text(title, color = tl.secondary, modifier = Modifier.width(96.dp))
        Text(value, color = tl.text, fontFamily = FontFamily.Monospace)
    }
}

@Composable
private fun AddPeerDialog(onDismiss: () -> Unit) {
    var ip by remember { mutableStateOf("") }
    var port by remember { mutableStateOf("") }
    var keep by remember { mutableStateOf(false) }
    val ipOk = Regex("""^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$""").matchEntire(ip.trim())
        ?.groupValues?.drop(1)?.all { it.toInt() in 0..255 } == true
    val portVal = if (port.isBlank()) NodeRepository.LISTEN_PORT.toInt() else port.toIntOrNull()?.takeIf { it in 1..65535 }
    val canConnect = ipOk && portVal != null
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    fun connect() {
        if (!canConnect) return
        val ok = if (keep) NodeRepository.pinSite(ip.trim(), portVal!!.toUShort(), "")
        else true.also { NodeRepository.addPeer(ip.trim(), portVal!!.toUShort()) }
        if (ok) onDismiss()
    }
    LaunchedEffect(Unit) {
        delay(150) // let the dialog window gain focus first
        focus.requestFocus()
        keyboard?.show()
    }

    IosAlert(
        title = "Connect by IP Address",
        message = "Use this when multicast discovery is blocked, e.g. on some hotspots.",
        onDismiss = onDismiss,
        actions = listOf(
            AlertAction("Cancel", onClick = onDismiss),
            AlertAction("Connect", bold = true, enabled = canConnect, onClick = ::connect),
        ),
    ) {
        IosFieldGroup(
            listOf(
                IosField(
                    ip, { ip = it.replace(',', '.').filter { c -> c.isDigit() || c == '.' }.take(15) }, "IP address (192.168.49.1)",
                    // Uri keyboard always has a "." key (some number pads only offer ",").
                    keyboard = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Next, autoCorrectEnabled = false),
                    modifier = Modifier.focusRequester(focus),
                ),
                IosField(
                    port, { port = it.filter(Char::isDigit).take(5) }, "Port (${NodeRepository.LISTEN_PORT})",
                    keyboard = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Done),
                    actions = KeyboardActions(onDone = { connect() }),
                ),
            ),
        )
        if (ip.isNotBlank() && !ipOk && ip.count { it == '.' } == 3 && !ip.endsWith(".")) {
            Text("Not a valid IPv4 address", color = tl.red, fontSize = 12.sp, modifier = Modifier.padding(top = 6.dp))
        }
        Row(Modifier.fillMaxWidth().padding(top = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("Keep reconnecting", color = tl.text, fontSize = 15.sp)
                Text("For a device across a long-range Wi-Fi link", color = tl.secondary, fontSize = 12.sp)
            }
            Switch(checked = keep, onCheckedChange = { keep = it }, colors = SwitchDefaults.colors(checkedTrackColor = tl.green))
        }
    }
}

/** Bottom bar: who you are on the mesh (tap for Settings) and a quick “Add peer” action. */
@Composable
private fun IdentityBar(name: String, peerId: String, port: Int, onProfile: () -> Unit, onAddPeer: () -> Unit) {
    Surface(color = tl.card) {
        Column {
            HorizontalDivider(thickness = 0.5.dp, color = tl.separator)
            Row(
                Modifier.fillMaxWidth().padding(start = 8.dp, end = 12.dp, top = 8.dp, bottom = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    Modifier.weight(1f).clip(RoundedCornerShape(12.dp)).clickable(onClick = onProfile)
                        .padding(horizontal = 8.dp, vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    val avatar by NodeRepository.avatar.collectAsStateWithLifecycle()
                    ProfileAvatar(avatar, 38.dp) { InitialAvatar(name, 38.dp) }
                    Spacer(Modifier.width(12.dp))
                    Column {
                        Text(name, color = tl.text, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(
                            "${peerId.take(8)} · port $port",
                            color = tl.secondary, fontSize = 12.sp, fontFamily = FontFamily.Monospace, maxLines = 1,
                        )
                    }
                }
                IconButton(onClick = onAddPeer, modifier = Modifier.size(52.dp)) {
                    Icon(Icons.Outlined.AddCircleOutline, "Add peer by IP address", tint = tl.accent, modifier = Modifier.size(36.dp))
                }
            }
        }
    }
}
