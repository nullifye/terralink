package my.rfhn.app.terralink.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Bluetooth
import androidx.compose.material.icons.filled.CellTower
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import my.rfhn.app.terralink.core.NodeRepository
import my.rfhn.app.terralink.radio.LoraRadio
import uniffi.terralink_core.PinnedSite
import uniffi.terralink_core.RadioStatus

/** Settings → LoRa radio: find, connect and forget a Meshtastic radio, and its status. */
@Composable
fun LoraRadioSection() {
    val lora = NodeRepository.lora
    SectionHeader("LoRa radio")
    if (lora == null) {
        GroupCard { ListRow(Icons.Filled.CellTower, tl.secondary, "Radio is off", "Start TerraLink to use a LoRa radio") }
        return
    }
    val state by lora.state.collectAsStateWithLifecycle()
    val found by lora.found.collectAsStateWithLifecycle()
    val scanning by lora.scanning.collectAsStateWithLifecycle()
    var status by remember { mutableStateOf<List<RadioStatus>>(emptyList()) }
    LaunchedEffect(Unit) {
        while (true) {
            status = NodeRepository.radioStatus()
            delay(2_000)
        }
    }
    GroupCard {
        if (state.phase == LoraRadio.Phase.NONE) {
            ListRow(
                Icons.Filled.Search, tl.accent, if (scanning) "Looking for radios…" else "Find LoRa radios",
                "Meshtastic radios nearby, over Bluetooth",
                onClick = if (scanning) null else lora::scan,
            ) { if (scanning) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = tl.accent) }
            found.forEach { f ->
                RowDivider()
                ListRow(
                    Icons.Filled.CellTower, tl.amber, f.name, "${f.rssi} dBm",
                    onClick = { lora.connect(f.address, f.name) },
                ) { Text("Connect", color = tl.accent, fontWeight = FontWeight.SemiBold) }
            }
            if (state.detail.isNotBlank()) {
                RowDivider()
                Text(state.detail, color = tl.orange, fontSize = 13.sp, modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp))
            }
        } else {
            val core = status.firstOrNull()
            val line = when (state.phase) {
                LoraRadio.Phase.PAIRING -> "Pairing · ${state.detail}"
                LoraRadio.Phase.CONNECTING -> "Connecting…"
                LoraRadio.Phase.WAITING -> state.detail.ifBlank { "Reconnecting…" }
                else -> when {
                    core == null || !core.ready -> "Connected · setting up"
                    else -> {
                        val n = core.loraPeers.toInt()
                        "Connected · $n TerraLink ${if (n == 1) "peer" else "peers"} via LoRa" +
                            if (core.queued.toInt() > 0) " · ${core.queued} waiting for airtime" else ""
                    }
                }
            }
            val ready = state.phase == LoraRadio.Phase.CONNECTED && core?.ready == true
            ListRow(Icons.Filled.CellTower, if (ready) tl.amber else tl.secondary, state.name.ifBlank { "LoRa radio" }, line) {
                Text("Forget", color = tl.red, modifier = Modifier.clip(CircleShape).clickable(onClick = lora::forget).padding(4.dp))
            }
        }
    }
    SectionFooter(
        "A LoRa board running the open Meshtastic firmware reaches 2–10 km per hop. Give every radio the same " +
            "private channel (its own key) in the Meshtastic app first. LoRa carries short, encrypted text only, " +
            "slowly: voice needs Wi-Fi or Bluetooth.",
    )
}

/** Settings → Pinned sites: addresses kept connected across routed long-range Wi-Fi links. */
@Composable
fun PinnedSitesSection() {
    var sites by remember { mutableStateOf<List<PinnedSite>>(emptyList()) }
    var adding by remember { mutableStateOf(false) }
    var tick by remember { mutableIntStateOf(0) }
    LaunchedEffect(tick) {
        while (true) {
            sites = NodeRepository.pinnedSites()
            delay(3_000)
        }
    }
    if (adding) AddSiteDialog { adding = false; tick++ }
    SectionHeader("Pinned sites")
    GroupCard {
        sites.forEachIndexed { i, s ->
            if (i > 0) RowDivider()
            PinnedSiteRow(s) {
                NodeRepository.unpinSite(s.address, s.port)
                tick++
            }
        }
        if (sites.isNotEmpty()) RowDivider()
        ListRow(Icons.Filled.Add, tl.accent, "Pin a site", "A device's IP address across a long-range Wi-Fi link", onClick = { adding = true })
    }
    SectionFooter(
        "TerraLink keeps re-dialling pinned addresses. Use it for an always-on device at another site that a " +
            "routed point-to-point Wi-Fi link reaches; pin each other on both sides. Bridged links need nothing.",
    )
}

/**
 * One pinned site: its name, a coloured status dot and word, then the address on its own line. The device's
 * own name is added only when it differs from the label.
 */
@Composable
private fun PinnedSiteRow(s: PinnedSite, onRemove: () -> Unit) {
    val address = "${s.address}:${s.port}"
    val title = s.label.ifBlank { s.peerName.ifBlank { address } }
    val statusColor = if (s.connected) tl.green else tl.orange
    val status = when {
        !s.connected -> "Not answering"
        s.peerName.isNotBlank() && s.peerName != title -> "Connected to ${s.peerName}"
        else -> "Connected"
    }
    Row(
        Modifier.fillMaxWidth().padding(start = 14.dp, end = 10.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconTile(Icons.Filled.PushPin, if (s.connected) tl.green else tl.secondary)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(title, color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(7.dp).clip(CircleShape).background(statusColor))
                Spacer(Modifier.width(6.dp))
                Text(status, color = statusColor, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (title != address) Text(address, color = tl.secondary, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Text(
            "Remove",
            color = tl.red,
            fontSize = 15.sp,
            modifier = Modifier.clip(CircleShape).clickable(onClick = onRemove).padding(horizontal = 6.dp, vertical = 4.dp),
        )
    }
}

@Composable
private fun AddSiteDialog(onDismiss: () -> Unit) {
    var ip by remember { mutableStateOf("") }
    var port by remember { mutableStateOf("") }
    var label by remember { mutableStateOf("") }
    val ipOk = Regex("""^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$""").matchEntire(ip.trim())
        ?.groupValues?.drop(1)?.all { it.toInt() in 0..255 } == true
    val portVal = if (port.isBlank()) NodeRepository.LISTEN_PORT.toInt() else port.toIntOrNull()?.takeIf { it in 1..65535 }
    val ok = ipOk && portVal != null
    val focus = remember { FocusRequester() }
    fun save() {
        if (ok && NodeRepository.pinSite(ip.trim(), portVal!!.toUShort(), label.trim())) onDismiss()
    }
    LaunchedEffect(Unit) {
        delay(150)
        focus.requestFocus()
    }
    IosAlert(
        title = "Pin a Site",
        message = "TerraLink keeps this address connected.",
        onDismiss = onDismiss,
        actions = listOf(
            AlertAction("Cancel", onClick = onDismiss),
            AlertAction("Pin", bold = true, enabled = ok, onClick = ::save),
        ),
    ) {
        IosFieldGroup(
            listOf(
                IosField(
                    ip, { ip = it.replace(',', '.').filter { c -> c.isDigit() || c == '.' }.take(15) }, "IP address (10.20.0.5)",
                    keyboard = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Next, autoCorrectEnabled = false),
                    modifier = Modifier.focusRequester(focus),
                ),
                IosField(
                    port, { port = it.filter(Char::isDigit).take(5) }, "Port (${NodeRepository.LISTEN_PORT})",
                    keyboard = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Next),
                ),
                IosField(
                    label, { label = it.take(48) }, "Name (Hill clinic)",
                    keyboard = KeyboardOptions(imeAction = ImeAction.Done),
                    actions = KeyboardActions(onDone = { save() }),
                ),
            ),
        )
    }
}

/** Settings → Bluetooth Long Range (LE Coded PHY). */
@Composable
fun BluetoothLongRangeSection() {
    val on by NodeRepository.longRange.collectAsStateWithLifecycle()
    val supported by NodeRepository.longRangeSupported.collectAsStateWithLifecycle()
    SectionHeader("Bluetooth")
    GroupCard {
        Row(
            Modifier.fillMaxWidth().padding(start = 14.dp, end = 12.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconTile(Icons.Filled.Bluetooth, if (supported == false) tl.secondary else tl.indigo)
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f)) {
                Text("Long Range", color = tl.text, fontSize = 16.sp, fontWeight = FontWeight.Medium)
                Text(
                    when (supported) {
                        false -> "Not supported on this phone"
                        null -> "Start TerraLink to check this phone"
                        else -> "Up to about 1 km between phones that have it"
                    },
                    color = tl.secondary, fontSize = 13.sp,
                )
            }
            Switch(
                checked = on && supported != false,
                enabled = supported == true,
                onCheckedChange = { NodeRepository.setLongRange(it) },
                colors = SwitchDefaults.colors(checkedTrackColor = tl.green),
            )
        }
    }
    SectionFooter(
        "Bluetooth Long Range (LE Coded PHY) reaches several times farther than normal Bluetooth, in the open. " +
            "Links to phones that have it switch to Long Range by themselves when the signal weakens, and back to " +
            "faster normal Bluetooth when it is strong again. Calls keep going on Long Range at lower quality. " +
            "Macs and older phones use normal range.",
    )
}
