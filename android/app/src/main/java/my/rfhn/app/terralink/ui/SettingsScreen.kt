package my.rfhn.app.terralink.ui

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
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Checklist
import androidx.compose.material.icons.filled.DoneAll
import androidx.compose.material.icons.filled.Eco
import androidx.compose.material.icons.filled.Insights
import androidx.compose.material.icons.filled.NotificationsActive
import androidx.compose.material.icons.filled.PowerSettingsNew
import androidx.compose.material.icons.filled.RestartAlt
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import my.rfhn.app.terralink.core.BeaconMode
import my.rfhn.app.terralink.core.AlertCenter
import my.rfhn.app.terralink.core.NodeRepository
import my.rfhn.app.terralink.core.PowerPolicy
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.filled.Edit
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import kotlinx.coroutines.delay
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import androidx.compose.foundation.layout.Box
import androidx.compose.material.icons.filled.Inbox
import uniffi.terralink_core.MailboxUsage

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(onBack: () -> Unit, onDiagnostics: () -> Unit, onSetupCheck: () -> Unit, onQuit: () -> Unit) {
    val mode by NodeRepository.beaconMode.collectAsStateWithLifecycle()
    val identity by NodeRepository.identity.collectAsStateWithLifecycle()
    val conn by NodeRepository.connectivity.collectAsStateWithLifecycle()
    val name by NodeRepository.displayName.collectAsStateWithLifecycle()
    var renaming by remember { mutableStateOf(false) }
    if (renaming) RenameDialog(identity?.displayName ?: name) { renaming = false }
    var pickingIcon by remember { mutableStateOf(false) }
    if (pickingIcon) ProfileIconSheet { pickingIcon = false }
    val avatar by NodeRepository.avatar.collectAsStateWithLifecycle()
    var quitting by remember { mutableStateOf(false) }
    if (quitting) {
        IosAlert(
            title = "Stop the radio?",
            message = "Peers can't reach you until you open TerraLink again.",
            onDismiss = { quitting = false },
            actions = listOf(
                AlertAction("Cancel") { quitting = false },
                AlertAction("Stop", bold = true, destructive = true) {
                    quitting = false
                    onQuit()
                },
            ),
        )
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
                title = { Text("Settings", fontWeight = FontWeight.SemiBold, color = tl.text) },
            )
        },
    ) { pad ->
        Column(Modifier.fillMaxSize().padding(pad).verticalScroll(rememberScrollState())) {
            SectionHeader("Identity")
            GroupCard {
                LabeledRow("Display name", identity?.displayName ?: name, editable = true) { renaming = true }
                RowDivider(16.dp)
                Row(
                    Modifier.fillMaxWidth().clickable { pickingIcon = true }.padding(horizontal = 16.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("Profile icon", color = tl.secondary, fontSize = 15.sp, modifier = Modifier.width(110.dp))
                    Box(Modifier.weight(1f)) {
                        ProfileAvatar(avatar, 30.dp) { Text("None", color = tl.text, fontSize = 15.sp) }
                    }
                    Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = tl.secondary)
                }
                RowDivider(16.dp)
                LabeledRow("Peer ID", identity?.peerId ?: "—", mono = true)
                RowDivider(16.dp)
                LabeledRow("Listen port", "${identity?.listenPort ?: NodeRepository.LISTEN_PORT}", mono = true)
                RowDivider(16.dp)
                LabeledRow("Network", listOfNotNull(conn.mode, conn.address).joinToString(" "))
            }

            SectionFooter("Tap your name or icon to change it. Nearby devices see the change within a few seconds.")

            SectionHeader("Discovery")
            GroupCard {
                BeaconMode.entries.forEachIndexed { i, m ->
                    if (i > 0) RowDivider()
                    val emergency = m == BeaconMode.EMERGENCY
                    ListRow(
                        icon = if (emergency) Icons.Filled.Bolt else Icons.Filled.Eco,
                        tint = if (emergency) tl.orange else tl.green,
                        title = m.label,
                        subtitle = if (emergency) "Reachable with the screen off, more battery" else "Saves battery, sleeps with the screen off",
                        onClick = { NodeRepository.setBeaconMode(m) },
                    ) { if (m == mode) Icon(Icons.Filled.Check, "Selected", tint = tl.accent) }
                }
            }
            SectionFooter(
                "Emergency mode finds peers fastest and keeps the processor awake, so peers can reach you with the " +
                    "screen off. In Eco mode the phone sleeps and checks in every 10 to 20 minutes: between checks peers may " +
                    "lose you, and messages can arrive late. Below ${PowerPolicy.LOW_PERCENT}% battery, Emergency works like " +
                    "Eco until ${PowerPolicy.RECOVERED_PERCENT}% or charging.",
            )

            BluetoothLongRangeSection()
            LoraRadioSection()
            PinnedSitesSection()

            val trustedOnly by NodeRepository.trustedOnly.collectAsStateWithLifecycle()
            SectionHeader("Privacy")
            GroupCard {
                Row(
                    Modifier.fillMaxWidth().padding(start = 14.dp, end = 12.dp, top = 6.dp, bottom = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconTile(Icons.Filled.Shield, tl.green)
                    Spacer(Modifier.width(14.dp))
                    Column(Modifier.weight(1f)) {
                        Text("Trusted Peers Only", color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.Medium)
                        Text("Strangers' messages become requests", color = tl.secondary, fontSize = 13.sp)
                    }
                    Switch(
                        checked = trustedOnly,
                        onCheckedChange = { NodeRepository.setTrustedOnly(it) },
                        colors = SwitchDefaults.colors(checkedTrackColor = tl.green),
                    )
                }
                RowDivider()
                val readReceipts by NodeRepository.readReceipts.collectAsStateWithLifecycle()
                Row(
                    Modifier.fillMaxWidth().padding(start = 14.dp, end = 12.dp, top = 6.dp, bottom = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconTile(Icons.Filled.DoneAll, tl.accent)
                    Spacer(Modifier.width(14.dp))
                    Column(Modifier.weight(1f)) {
                        Text("Read Receipts", color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.Medium)
                        Text("Let senders see when you've read", color = tl.secondary, fontSize = 13.sp)
                    }
                    Switch(
                        checked = readReceipts,
                        onCheckedChange = { NodeRepository.setReadReceipts(it) },
                        colors = SwitchDefaults.colors(checkedTrackColor = tl.green),
                    )
                }
                RowDivider()
                val loud by AlertCenter.loud.collectAsStateWithLifecycle()
                Row(
                    Modifier.fillMaxWidth().padding(start = 14.dp, end = 12.dp, top = 6.dp, bottom = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconTile(Icons.Filled.NotificationsActive, tl.red)
                    Spacer(Modifier.width(14.dp))
                    Column(Modifier.weight(1f)) {
                        Text("Loud alerts from trusted people", color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.Medium)
                        Text("Ring and SOS sound even on silent", color = tl.secondary, fontSize = 13.sp)
                    }
                    Switch(
                        checked = loud,
                        onCheckedChange = { AlertCenter.setLoud(it) },
                        colors = SwitchDefaults.colors(checkedTrackColor = tl.green),
                    )
                }
            }
            SectionFooter(
                "When on, only trusted peers can call you or send messages that alert you. Messages from others " +
                    "arrive silently as requests. Emergency broadcasts still reach you unless the sender is blocked. " +
                    "Long-press a nearby peer to trust or block it. With read receipts off, you don't send them, " +
                    "in direct chats or groups, and devices on TerraLink 0.5.2 or older never show them. With loud alerts off, Ring and SOS arrive as " +
                    "ordinary notifications.",
            )

            MailboxSection()

            UpdatesSection()

            SectionHeader("Troubleshooting")
            GroupCard {
                ListRow(
                    Icons.Filled.Insights, tl.accent, "Diagnostics",
                    subtitle = "Routes, lost peers and link trouble",
                    onClick = onDiagnostics,
                ) { Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = tl.secondary) }
                RowDivider()
                ListRow(
                    Icons.Filled.Checklist, tl.green, "Setup Check",
                    subtitle = "Bluetooth, permissions and battery settings",
                    onClick = onSetupCheck,
                ) { Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = tl.secondary) }
            }
            SectionFooter("Share the diagnostics report when a device can't see another.")

            SectionHeader("Radio")
            val afterReboot by NodeRepository.startAfterReboot.collectAsStateWithLifecycle()
            GroupCard {
                Row(
                    Modifier.fillMaxWidth().padding(start = 14.dp, end = 12.dp, top = 6.dp, bottom = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconTile(Icons.Filled.RestartAlt, tl.accent)
                    Spacer(Modifier.width(14.dp))
                    Column(Modifier.weight(1f)) {
                        Text("Start after reboot", color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.Medium)
                        Text("Once the phone is unlocked", color = tl.secondary, fontSize = 13.sp)
                    }
                    Switch(
                        checked = afterReboot,
                        onCheckedChange = { NodeRepository.setStartAfterReboot(it) },
                        colors = SwitchDefaults.colors(checkedTrackColor = tl.green),
                    )
                }
                RowDivider()
                ListRow(Icons.Filled.PowerSettingsNew, tl.red, "Stop radio & quit", titleColor = tl.red, onClick = { quitting = true })
            }
            SectionFooter(
                "While running, TerraLink keeps a notification so peers can reach you with the screen off. After you stop " +
                    "the radio, it stays off until you open TerraLink again.",
            )
            Spacer(Modifier.height(24.dp))
        }
    }
}

@Composable
private fun LabeledRow(title: String, value: String, mono: Boolean = false, editable: Boolean = false, onClick: (() -> Unit)? = null) {
    Row(
        Modifier.fillMaxWidth()
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(title, color = tl.secondary, fontSize = 15.sp, modifier = Modifier.width(110.dp))
        if (editable) {
            Text(value, color = tl.text, fontSize = 15.sp, modifier = Modifier.weight(1f))
            Icon(Icons.Filled.Edit, "Edit", tint = tl.accent, modifier = Modifier.size(18.dp))
        } else {
            SelectionContainer {
                Text(value, color = tl.text, fontSize = if (mono) 13.sp else 15.sp, fontFamily = if (mono) FontFamily.Monospace else null)
            }
        }
    }
}

/** iOS-style rename prompt. */
@Composable
private fun RenameDialog(current: String, onDismiss: () -> Unit) {
    var text by remember { mutableStateOf(TextFieldValue(current, TextRange(0, current.length))) }
    val clean = text.text.trim()
    val canSave = clean.isNotEmpty() && clean != current
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    fun save() {
        if (canSave && NodeRepository.rename(clean)) onDismiss()
    }
    LaunchedEffect(Unit) {
        delay(150) // let the dialog window gain focus first
        focus.requestFocus()
        keyboard?.show()
    }
    IosAlert(
        title = "Display Name",
        message = "This is how you appear to nearby TerraLink devices.",
        onDismiss = onDismiss,
        actions = listOf(
            AlertAction("Cancel", onClick = onDismiss),
            AlertAction("Save", bold = true, enabled = canSave, onClick = ::save),
        ),
    ) {
        val shape = RoundedCornerShape(8.dp)
        BasicTextField(
            value = text,
            onValueChange = { if (it.text.length <= 48) text = it },
            singleLine = true,
            textStyle = TextStyle(color = tl.text, fontSize = 16.sp),
            cursorBrush = SolidColor(tl.accent),
            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Words, imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { save() }),
            modifier = Modifier.fillMaxWidth().focusRequester(focus)
                .clip(shape)
                .background(if (tl.dark) Color(0xFF1C1C1E) else Color.White)
                .border(0.5.dp, tl.separator, shape)
                .padding(horizontal = 10.dp, vertical = 9.dp),
        )
    }
}

/** "Hold messages for others": this device keeps sealed mail for peers who are away. */
@Composable
private fun MailboxSection() {
    var usage by remember { mutableStateOf<MailboxUsage?>(null) }
    var enabled by remember { mutableStateOf(true) }
    LaunchedEffect(Unit) {
        usage = withContext(Dispatchers.IO) { NodeRepository.mailboxUsage() }
        usage?.let { enabled = it.enabled }
    }
    SectionHeader("Mailbox")
    GroupCard {
        Row(
            Modifier.fillMaxWidth().padding(start = 14.dp, end = 12.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconTile(Icons.Filled.Inbox, tl.indigo)
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f)) {
                Text("Hold messages for others", color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.Medium)
                Text("Sealed: this device can't read them", color = tl.secondary, fontSize = 13.sp)
            }
            Switch(
                checked = enabled,
                onCheckedChange = {
                    enabled = it
                    NodeRepository.setMailboxEnabled(it)
                    usage = NodeRepository.mailboxUsage()
                },
                colors = SwitchDefaults.colors(checkedTrackColor = tl.green),
            )
        }
    }
    SectionFooter(
        "When this device can reach someone whose messages are waiting for a person who is away, it keeps " +
            "those messages sealed (up to 8 MB, for 7 days) and hands them over when that person is back. It also carries " +
            "messages of groups it isn't in, for a day. It can't read any of them.",
    )
    val u = usage
    if (u != null && u.messages > 0u) {
        val kb = ((u.bytes + 1023u) / 1024u).coerceAtLeast(1u)
        val msgs = if (u.messages == 1u) "1 message" else "${u.messages} messages"
        val people = if (u.recipients == 1u) "1 person" else "${u.recipients} people"
        SectionFooter("Holding $msgs for $people ($kb KB)")
    }
}
