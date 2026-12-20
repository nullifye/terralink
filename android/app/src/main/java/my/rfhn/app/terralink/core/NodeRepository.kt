package my.rfhn.app.terralink.core

import android.annotation.SuppressLint
import android.content.Context
import android.util.Log
import my.rfhn.app.terralink.audio.CallAudio
import my.rfhn.app.terralink.audio.Ringback
import my.rfhn.app.terralink.audio.Ringer
import my.rfhn.app.terralink.audio.VoicePlayer
import my.rfhn.app.terralink.net.NetworkWatch
import my.rfhn.app.terralink.net.WifiDirect
import my.rfhn.app.terralink.service.KeepAwake
import my.rfhn.app.terralink.service.Notifications
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import uniffi.terralink_core.AlertState
import uniffi.terralink_core.CallMode
import uniffi.terralink_core.CallOutcome
import uniffi.terralink_core.CallState
import uniffi.terralink_core.CallStats
import uniffi.terralink_core.ChatMessage
import uniffi.terralink_core.DeliveryStatus
import uniffi.terralink_core.GroupInfo
import uniffi.terralink_core.GroupReceipts
import uniffi.terralink_core.LocalIdentity
import uniffi.terralink_core.LoudAlert
import uniffi.terralink_core.MailboxUsage
import uniffi.terralink_core.MessageInfo
import uniffi.terralink_core.NodeConfig
import uniffi.terralink_core.NodeEventHandler
import uniffi.terralink_core.PeerDetails
import uniffi.terralink_core.PeerInfo
import uniffi.terralink_core.PinnedSite
import uniffi.terralink_core.RadioStatus
import uniffi.terralink_core.SavedPeerRecord
import uniffi.terralink_core.SoundMode
import uniffi.terralink_core.TerraLinkException
import java.io.File
import kotlin.math.roundToInt

/**
 * App-wide state holder around the Rust core. Core callbacks arrive on the core's
 * network thread; every update goes through thread-safe StateFlows.
 */
object NodeRepository {
    const val LISTEN_PORT: UShort = 45001u
    private const val TAG = "TerraLink"

    private lateinit var app: Context
    private val prefs by lazy { app.getSharedPreferences("terralink", Context.MODE_PRIVATE) }
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    lateinit var wifiDirect: WifiDirect
        private set
    private lateinit var callAudio: CallAudio
    private lateinit var ringer: Ringer
    private val ringback = Ringback()

    private val _running = MutableStateFlow(false)
    val running: StateFlow<Boolean> = _running.asStateFlow()

    private val _displayName = MutableStateFlow("")
    val displayName: StateFlow<String> = _displayName.asStateFlow()

    private val _identity = MutableStateFlow<LocalIdentity?>(null)
    val identity: StateFlow<LocalIdentity?> = _identity.asStateFlow()

    private val _peers = MutableStateFlow<Map<String, PeerInfo>>(emptyMap())
    val peers: StateFlow<Map<String, PeerInfo>> = _peers.asStateFlow()

    private val _messages = MutableStateFlow<Map<String, List<ChatMessage>>>(emptyMap())
    val messages: StateFlow<Map<String, List<ChatMessage>>> = _messages.asStateFlow()

    /** Unread messages per channel, kept by the core so they survive a restart. */
    private val _unread = MutableStateFlow<Map<String, Int>>(emptyMap())
    val unread: StateFlow<Map<String, Int>> = _unread.asStateFlow()

    /** Channels with older messages than those loaded. */
    private val _hasEarlier = MutableStateFlow<Map<String, Boolean>>(emptyMap())
    val hasEarlier: StateFlow<Map<String, Boolean>> = _hasEarlier.asStateFlow()

    private val _readReceipts = MutableStateFlow(true)
    /** Tell senders when their direct messages have been read. */
    val readReceipts: StateFlow<Boolean> = _readReceipts.asStateFlow()

    private val _call = MutableStateFlow<ActiveCall?>(null)
    val call: StateFlow<ActiveCall?> = _call.asStateFlow()

    private val _stats = MutableStateFlow<CallStats?>(null)
    val stats: StateFlow<CallStats?> = _stats.asStateFlow()

    /** Who is talking on the other end(s) of a walkie-talkie call, in the order they started. */
    private val _talking = MutableStateFlow<Set<String>>(emptySet())
    val talking: StateFlow<Set<String>> = _talking.asStateFlow()

    /** Who is in the group call now: the host first, this device included. */
    private val _participants = MutableStateFlow<List<String>>(emptyList())
    val participants: StateFlow<List<String>> = _participants.asStateFlow()

    /** Every group this device is or was in (a left group keeps its history, read-only). */
    private val _groups = MutableStateFlow<Map<String, GroupInfo>>(emptyMap())
    val groups: StateFlow<Map<String, GroupInfo>> = _groups.asStateFlow()

    private val _pttActive = MutableStateFlow(false)
    val pttActive: StateFlow<Boolean> = _pttActive.asStateFlow()

    private val _muted = MutableStateFlow(false)
    val muted: StateFlow<Boolean> = _muted.asStateFlow()

    private val _speaker = MutableStateFlow(false)
    val speaker: StateFlow<Boolean> = _speaker.asStateFlow()

    private val _beaconMode = MutableStateFlow(BeaconMode.EMERGENCY)
    /** The mode the user chose; [effectiveMode] is the one in use. */
    val beaconMode: StateFlow<BeaconMode> = _beaconMode.asStateFlow()

    private val _lowBattery = MutableStateFlow(false)
    val lowBattery: StateFlow<Boolean> = _lowBattery.asStateFlow()

    private val _effectiveMode = MutableStateFlow(BeaconMode.EMERGENCY)
    /** The chosen mode, or Eco while the battery is low. */
    val effectiveMode: StateFlow<BeaconMode> = _effectiveMode.asStateFlow()

    private val _startAfterReboot = MutableStateFlow(true)
    val startAfterReboot: StateFlow<Boolean> = _startAfterReboot.asStateFlow()

    /** False after "Stop radio & quit", until the app is opened again: nothing may restart the radio then. */
    @Volatile var radioWanted = true
        private set

    private val _connectivity = MutableStateFlow(ConnectivityInfo("Offline", null))
    val connectivity: StateFlow<ConnectivityInfo> = _connectivity.asStateFlow()

    /** Every peer seen before (trusted first, then most recent), from the core's database. */
    private val _known = MutableStateFlow<List<SavedPeerRecord>>(emptyList())
    val known: StateFlow<List<SavedPeerRecord>> = _known.asStateFlow()

    /** This device's profile icon (see ProfileIcon): 0 = none. */
    private val _avatar = MutableStateFlow<UShort>(0u)
    val avatar: StateFlow<UShort> = _avatar.asStateFlow()
    /** Picked while the radio was off: applied when it starts. */
    @Volatile private var pendingAvatar: UShort? = null

    private val _trustedOnly = MutableStateFlow(false)
    val trustedOnly: StateFlow<Boolean> = _trustedOnly.asStateFlow()

    /** The LoRa radio driver while the service runs. */
    @Volatile var lora: my.rfhn.app.terralink.radio.LoraRadio? = null

    private val _longRange = MutableStateFlow(true)
    /** Bluetooth Long Range (Coded PHY) adverts and links, when the phone supports them. */
    val longRange: StateFlow<Boolean> = _longRange.asStateFlow()

    private val _longRangeSupported = MutableStateFlow<Boolean?>(null)
    val longRangeSupported: StateFlow<Boolean?> = _longRangeSupported.asStateFlow()

    private val _error = MutableStateFlow<String?>(null)
    val error: StateFlow<String?> = _error.asStateFlow()

    /** Channel currently on screen (suppresses unread counts & notifications). */
    @Volatile var openChannelKey: String? = null
    @Volatile var uiVisible = false

    private var statsJob: Job? = null
    private var netJob: Job? = null
    /** A network change waiting out its debounce. */
    private var netChange: Job? = null
    private lateinit var networkWatch: NetworkWatch
    /** The network last reported to the core (mode and address). */
    @Volatile private var advertised: ConnectivityInfo? = null
    @Volatile private var battery: Pair<UByte, Boolean>? = null
    @Volatile private var sound: Pair<SoundMode, UByte>? = null

    fun init(context: Context) {
        app = context.applicationContext
        _displayName.value = prefs.getString("name", "") ?: ""
        _longRange.value = prefs.getBoolean("ble_long_range", true)
        _beaconMode.value = runCatching { BeaconMode.valueOf(prefs.getString("beacon", "") ?: "") }
            .getOrDefault(BeaconMode.EMERGENCY)
        _effectiveMode.value = _beaconMode.value
        _startAfterReboot.value = prefs.getBoolean("start_after_reboot", true)
        radioWanted = prefs.getBoolean("radio_wanted", true)
        wifiDirect = WifiDirect(app) { refreshConnectivity() }
        networkWatch = NetworkWatch(app) { networkChanged() }
        callAudio = CallAudio(app)
        ringer = Ringer(app)
    }

    fun hasIdentity() = _displayName.value.isNotBlank()

    /** Written at once: the process may end right after. */
    @SuppressLint("ApplySharedPref")
    fun setRadioWanted(wanted: Boolean) {
        if (radioWanted == wanted) return
        radioWanted = wanted
        prefs.edit().putBoolean("radio_wanted", wanted).commit()
    }

    fun setStartAfterReboot(on: Boolean) {
        _startAfterReboot.value = on
        prefs.edit().putBoolean("start_after_reboot", on).apply()
    }

    /** True the first time it is asked: the setup check is shown once on its own. */
    fun firstSetupCheck(): Boolean {
        if (prefs.getBoolean("setup_check_shown", false)) return false
        prefs.edit().putBoolean("setup_check_shown", true).apply()
        return true
    }

    fun setDisplayName(name: String) {
        val clean = name.trim().take(48)
        _displayName.value = clean
        prefs.edit().putString("name", clean).apply()
    }

    /** Renames this device while the radio runs; peers pick up the new name within a beacon. */
    fun rename(name: String): Boolean {
        val clean = name.trim().take(48)
        if (clean.isEmpty()) return false
        if (_running.value) {
            try {
                uniffi.terralink_core.setDisplayName(clean)
            } catch (e: Exception) {
                _error.value = "Could not rename: ${describe(e)}"
                return false
            }
            _identity.value = uniffi.terralink_core.localIdentity()
        }
        setDisplayName(clean)
        return true
    }

    // ---------------------------------------------------------------- lifecycle

    /** Called by the foreground service. */
    @Synchronized
    fun startNodeIfNeeded(): Boolean {
        if (_running.value) return true
        val name = _displayName.value.ifBlank { android.os.Build.MODEL }
        val dir = File(app.filesDir, "terralink").apply { mkdirs() }
        try {
            uniffi.terralink_core.startNode(
                NodeConfig(
                    displayName = name,
                    storageDir = dir.absolutePath,
                    listenPort = LISTEN_PORT,
                    beaconIntervalSecs = _effectiveMode.value.seconds,
                    enableDiscovery = true,
                    deviceBrand = android.os.Build.MANUFACTURER.replaceFirstChar { it.titlecase() },
                    deviceModel = android.os.Build.MODEL,
                    osVersion = "Android ${android.os.Build.VERSION.RELEASE}",
                    appVersion = appVersion,
                ),
                EventBridge,
            )
        } catch (_: TerraLinkException.AlreadyRunning) {
        } catch (e: Exception) {
            Log.e(TAG, "startNode failed", e)
            _error.value = "Could not start the radio node: ${describe(e)}"
            return false
        }
        _identity.value = uniffi.terralink_core.localIdentity()
        _peers.value = uniffi.terralink_core.listPeers().associateBy { it.peerId }
        _running.value = true
        advertised = null
        battery?.let { (p, c) -> uniffi.terralink_core.setBatteryStatus(p, c) }
        sound?.let { (m, v) -> uniffi.terralink_core.setSoundStatus(m, v) }
        _trustedOnly.value = uniffi.terralink_core.getTrustedOnlyMode()
        _readReceipts.value = uniffi.terralink_core.getReadReceipts()
        pendingAvatar?.let { uniffi.terralink_core.setAvatar(it) }
        pendingAvatar = null
        _avatar.value = uniffi.terralink_core.getAvatar()
        AlertCenter.nodeStarted()
        refreshKnown()
        loadChannel(Channel.Emergency)
        refreshGroups()
        refreshUnread()
        netJob?.cancel()
        wifiDirect.refresh()
        networkWatch.start()
        // Changes arrive from NetworkWatch; this only catches what it misses.
        netJob = scope.launch {
            while (isActive) {
                refreshConnectivity()
                delay(60_000)
            }
        }
        return true
    }

    @Synchronized
    fun stopNode() {
        if (!_running.value) return
        netJob?.cancel()
        netChange?.cancel()
        networkWatch.stop()
        statsJob?.cancel()
        callAudio.stop()
        VoicePlayer.stop()
        uniffi.terralink_core.stopNode()
        AlertCenter.nodeStopped()
        _running.value = false
        _peers.value = emptyMap()
        _call.value = null
        _participants.value = emptyList()
        _talking.value = emptySet()
    }

    /** From [NetworkWatch]: refresh once the burst of callbacks has settled. */
    @Synchronized
    private fun networkChanged() {
        netChange?.cancel()
        netChange = scope.launch {
            delay(500)
            refreshConnectivity()
        }
    }

    fun refreshConnectivity() {
        if (!::app.isInitialized) return
        val conn = Connectivity.current(wifiDirect.state.value, bluetoothLinksReady())
        _connectivity.value = conn
        // Mode or address: either change makes the core beacon fast for a while.
        if (_running.value && conn != advertised) {
            advertised = conn
            uniffi.terralink_core.setNetworkMode(conn.mode)
        }
    }

    /** Bluetooth is on and this device can carry messages over Bluetooth links. */
    private fun bluetoothLinksReady(): Boolean {
        if (!my.rfhn.app.terralink.ble.BleLinks.supported) return false
        val bt = app.getSystemService(Context.BLUETOOTH_SERVICE) as? android.bluetooth.BluetoothManager
        return runCatching { bt?.adapter?.isEnabled == true }.getOrDefault(false)
    }

    /** From [BatteryMonitor]; called only when the level or charging state changes. */
    fun setBattery(percent: UByte, charging: Boolean) {
        battery = percent to charging
        if (_running.value) uniffi.terralink_core.setBatteryStatus(percent, charging)
        _lowBattery.value = PowerPolicy.lowBattery(_lowBattery.value, percent.toInt(), charging)
        applyMode()
    }

    /** Puts the mode now in force (chosen mode, battery) into effect. */
    @Synchronized
    private fun applyMode() {
        val mode = PowerPolicy.effectiveMode(_beaconMode.value, _lowBattery.value)
        if (mode == _effectiveMode.value) return
        _effectiveMode.value = mode
        uniffi.terralink_core.setBeaconInterval(mode.seconds)
        ServiceLog.add("mode: ${mode.label}${if (_lowBattery.value) " (low battery)" else ""}")
    }

    /** The periodic check woke the phone: beacon fast for a moment, so peers see it and send what waits. */
    fun wakeMesh() {
        refreshConnectivity()
        if (_running.value) uniffi.terralink_core.setNetworkMode(_connectivity.value.mode)
    }

    /** From [SoundMonitor]; called only when the alert mode or ring volume changes. */
    fun setSound(mode: SoundMode, volume: UByte) {
        sound = mode to volume
        if (_running.value) uniffi.terralink_core.setSoundStatus(mode, volume)
    }

    /** BLE sighting of a peer (by PeerID prefix); the core smooths and throttles. */
    fun updateRssi(peerRef: String, rssi: Int) {
        if (_running.value) uniffi.terralink_core.updatePeerRssi(peerRef, rssi.coerceIn(-127, 20).toShort())
    }

    fun peerDetails(peerId: String): PeerDetails? =
        if (_running.value) uniffi.terralink_core.getPeerDetails(peerId) else null

    fun setPeerVerified(peerId: String, verified: Boolean): Boolean = try {
        uniffi.terralink_core.setPeerVerified(peerId, verified)
        true
    } catch (e: Exception) {
        _error.value = "Could not update verification: ${describe(e)}"
        false
    }

    /** This build's versionName (e.g. "0.3.0"). */
    val appVersion: String by lazy {
        runCatching { app.packageManager.getPackageInfo(app.packageName, 0).versionName }.getOrNull() ?: ""
    }

    fun setBeaconMode(mode: BeaconMode) {
        _beaconMode.value = mode
        prefs.edit().putString("beacon", mode.name).apply()
        applyMode()
    }

    fun setLongRange(on: Boolean) {
        _longRange.value = on
        prefs.edit().putBoolean("ble_long_range", on).apply()
    }

    /** From the service, once its Bluetooth beacon knows. */
    fun setLongRangeSupported(supported: Boolean) {
        _longRangeSupported.value = supported
    }

    fun radioStatus(): List<RadioStatus> =
        if (_running.value) uniffi.terralink_core.radioStatus() else emptyList()

    fun pinnedSites(): List<PinnedSite> =
        if (_running.value) uniffi.terralink_core.pinnedSites() else emptyList()

    /** Keeps `ip:port` connected (a device across a routed long-range Wi-Fi link). */
    fun pinSite(ip: String, port: UShort, label: String): Boolean = try {
        uniffi.terralink_core.addPinnedSite(ip, port, label)
        true
    } catch (e: Exception) {
        _error.value = "Could not pin $ip: ${describe(e)}"
        false
    }

    fun unpinSite(ip: String, port: UShort) {
        if (_running.value) uniffi.terralink_core.removePinnedSite(ip, port)
    }

    fun clearError() {
        _error.value = null
    }

    fun reportError(msg: String) {
        _error.value = msg
    }

    // ---------------------------------------------------------------- messaging

    private const val PAGE = 200

    fun loadChannel(channel: Channel) {
        scope.launch {
            val history = when (channel) {
                is Channel.Group -> uniffi.terralink_core.getGroupHistory(channel.groupId, PAGE.toUInt())
                else -> uniffi.terralink_core.getMessageHistory(channel.peerIdOrNull, PAGE.toUInt())
            }
            _messages.update { it + (channel.key to history) }
            _hasEarlier.update { it + (channel.key to (history.size == PAGE)) }
            if (uiVisible && openChannelKey == channel.key) markSeen(channel.key)
        }
    }

    /** Loads the page before the oldest message shown; returns how many were added. */
    suspend fun loadEarlier(channel: Channel): Int {
        val first = _messages.value[channel.key]?.firstOrNull()?.messageId ?: return 0
        val older = when (channel) {
            is Channel.Group -> uniffi.terralink_core.getGroupHistoryBefore(channel.groupId, first, PAGE.toUInt())
            else -> uniffi.terralink_core.getMessageHistoryBefore(channel.peerIdOrNull, first, PAGE.toUInt())
        }
        _hasEarlier.update { it + (channel.key to (older.size == PAGE)) }
        if (older.isNotEmpty()) _messages.update { it + (channel.key to (older + it[channel.key].orEmpty())) }
        return older.size
    }

    /** Messages in `channel` containing `query`, newest first (the core searches 1:1 chats and the Emergency Channel). */
    fun search(channel: Channel, query: String): List<ChatMessage> =
        if (query.isBlank() || !_running.value || channel is Channel.Group) emptyList()
        else uniffi.terralink_core.searchMessages(channel.peerIdOrNull, query.trim(), 200u)

    /** Shows the conversation from `messageId` (a search result) on, with earlier pages on request. */
    suspend fun jumpTo(channel: Channel, messageId: String): Boolean {
        if (channel is Channel.Group) return false
        val list = uniffi.terralink_core.getMessageHistoryFrom(channel.peerIdOrNull, messageId, 2000u)
        if (list.isEmpty()) return false
        _messages.update { it + (channel.key to list) }
        _hasEarlier.update { it + (channel.key to true) }
        return true
    }

    /** Re-reads unread counts from the core; blocked peers never show any. */
    fun refreshUnread() {
        if (!_running.value) return
        scope.launch {
            val counts = uniffi.terralink_core.getUnreadCounts()
                .filter { u -> u.peerId?.let { id -> knownPeer(id)?.isBlocked == true } != true }
                .associate { u ->
                    // A group's count has no peer id: check the group first, or it lands on the Emergency Channel.
                    val key = u.groupId?.let { Channel.Group(it).key } ?: u.peerId ?: Channel.Emergency.key
                    key to u.count.toInt()
                }
            _unread.value = counts
        }
    }

    /** The user is looking at this channel: its messages are read (and read receipts go out). */
    private fun markSeen(key: String) {
        if (!_running.value) return
        _unread.update { it - key }
        Notifications.cancelMessages(app, key)
        scope.launch {
            when (val channel = Channel.fromKey(key)) {
                Channel.Emergency -> uniffi.terralink_core.markRead(null)
                is Channel.Peer -> uniffi.terralink_core.markRead(channel.peerId)
                is Channel.Group -> uniffi.terralink_core.markGroupRead(channel.groupId)
            }
            refreshUnread()
        }
    }

    /** From the activity: the chat on screen (if any) has been seen. */
    fun screenShown() {
        openChannelKey?.let(::markSeen)
    }

    fun setReadReceipts(on: Boolean) {
        _readReceipts.value = on
        if (_running.value) uniffi.terralink_core.setReadReceipts(on)
    }

    /** The core's channel argument for 1:1 chats and the Emergency Channel (null); groups have their own calls. */
    private val Channel.peerIdOrNull: String? get() = (this as? Channel.Peer)?.peerId

    /** Puts a failed direct message back in the queue with a fresh set of attempts. */
    fun retry(messageId: String) {
        scope.launch {
            try {
                uniffi.terralink_core.retryMessage(messageId)
            } catch (e: Exception) {
                _error.value = "Couldn't retry: ${describe(e)}"
            }
        }
    }

    /** Sends a message; a [location] is added as the text's last line (see `with_location` in the core). */
    fun send(channel: Channel, text: String, location: android.location.Location? = null) {
        if (text.isBlank() && location == null) return
        scope.launch {
            try {
                val t = if (location == null) text.trim() else uniffi.terralink_core.withLocation(
                    text, location.latitude, location.longitude,
                    if (location.hasAccuracy()) location.accuracy.toDouble() else null,
                )
                when (channel) {
                    Channel.Emergency -> uniffi.terralink_core.sendBroadcastMessage(t)
                    is Channel.Peer -> uniffi.terralink_core.sendDirectMessage(channel.peerId, t)
                    is Channel.Group -> uniffi.terralink_core.sendGroupMessage(channel.groupId, t)
                }
            } catch (e: Exception) {
                _error.value = "Message not sent: ${describe(e)}"
            }
        }
    }

    /**
     * Sends a voice message (16 kHz mono PCM, 0.5–60 s). Encoding takes a moment, so it runs off
     * the main thread; errors show in the banner.
     */
    fun sendVoice(channel: Channel, pcm: ShortArray) {
        if (channel == Channel.Emergency) return
        scope.launch {
            try {
                val m = when (channel) {
                    is Channel.Peer -> uniffi.terralink_core.sendVoiceMessage(channel.peerId, pcm.asList())
                    is Channel.Group -> uniffi.terralink_core.sendGroupVoiceMessage(channel.groupId, pcm.asList())
                    Channel.Emergency -> return@launch
                }
                // Also reported through on_message_received; add it here in case that came first.
                addMessage(channelKey(m), m)
            } catch (e: Exception) {
                _error.value = when (e) {
                    is TerraLinkException.VoiceNeedsWifi -> "Voice messages need a Wi-Fi or Bluetooth route."
                    is TerraLinkException.PeerNeedsUpdate -> when (channel) {
                        is Channel.Peer -> "${peerName(channel.peerId)} needs TerraLink 0.8.0 or later for voice messages."
                        else -> "Some members need TerraLink 0.8.0 or later for voice messages."
                    }
                    is TerraLinkException.InvalidInput -> "Voice messages can be half a second to a minute long."
                    is TerraLinkException.NotGroupAdmin, is TerraLinkException.GroupNotFound, is TerraLinkException.GroupFull ->
                        groupError(e, "Voice message not sent")
                    else -> "Voice message not sent: ${describe(e)}"
                }
            }
        }
    }

    private fun addMessage(key: String, m: ChatMessage) {
        _messages.update { all ->
            val list = all[key] ?: return@update all
            if (list.any { it.messageId == m.messageId }) all else all + (key to withArrived(list, m, _hasEarlier.value[key] == true))
        }
    }

    /** Removes a message from this device (a message still waiting to go out is cancelled too). */
    fun deleteMessage(messageId: String) {
        if (VoicePlayer.state.value?.messageId == messageId) VoicePlayer.stop()
        _messages.update { all ->
            all.mapValues { (_, list) -> if (list.none { it.messageId == messageId }) list else list.filter { it.messageId != messageId } }
        }
        if (_running.value) scope.launch { uniffi.terralink_core.deleteMessage(messageId) }
    }

    /** Deletes a conversation's history on this device; the list empties at once, the rest when the job ends. */
    fun deleteChat(channel: Channel): Job? {
        if (!_running.value) return null
        VoicePlayer.stop()
        _messages.update { it + (channel.key to emptyList()) }
        _hasEarlier.update { it + (channel.key to false) }
        _unread.update { it - channel.key }
        Notifications.cancelMessages(app, channel.key)
        return scope.launch {
            when (channel) {
                Channel.Emergency -> uniffi.terralink_core.deleteEmergencyHistory()
                is Channel.Peer -> uniffi.terralink_core.deleteConversation(channel.peerId)
                is Channel.Group -> uniffi.terralink_core.deleteGroupHistory(channel.groupId)
            }
            refreshUnread()
        }
    }

    /** Timestamps, route and mailbox details of one message (call off the main thread). */
    fun messageInfo(messageId: String): MessageInfo? =
        if (_running.value) uniffi.terralink_core.getMessageInfo(messageId) else null

    /**
     * Pings a peer: label/value rows for peer info (round trip, hops, route, signal, or why not).
     * Blocks up to about 10 s: call it off the main thread.
     */
    fun ping(peerId: String): List<Pair<String, String>> = try {
        val r = uniffi.terralink_core.pingPeer(peerId)
        val rtt = r.rttMs
        if (rtt == null) listOf("Result" to "No reply")
        else buildList {
            add("Round trip" to "${rtt.roundToInt()} ms")
            if (r.hopsThere.toInt() > 0 || r.hopsBack.toInt() > 0) add("Hops" to "${r.hopsThere} there · ${r.hopsBack} back")
            r.route.ifBlank { null }?.let { add("Route" to it) }
            r.signal?.ifBlank { null }?.let { add("Signal" to it) }
        }
    } catch (e: TerraLinkException.PeerNeedsUpdate) {
        listOf("Result" to "Needs TerraLink 0.8.0 or later")
    } catch (e: TerraLinkException.PeerNotFound) {
        listOf("Result" to "Not reachable")
    } catch (e: Exception) {
        listOf("Result" to "Failed: ${describe(e)}")
    }

    // ---------------------------------------------------------------- mailbox & profile icon

    fun mailboxUsage(): MailboxUsage? = if (_running.value) uniffi.terralink_core.getMailboxUsage() else null

    fun setMailboxEnabled(on: Boolean) {
        if (_running.value) uniffi.terralink_core.setMailboxEnabled(on)
    }

    fun setAvatar(value: UShort) {
        _avatar.value = value
        if (_running.value) uniffi.terralink_core.setAvatar(value) else pendingAvatar = value
    }

    /** A peer's profile icon, live or last known; 0 = none. */
    fun avatarOf(peerId: String): UShort =
        _peers.value[peerId]?.avatar?.takeIf { it.toInt() != 0 } ?: knownPeer(peerId)?.avatar ?: 0u

    fun addPeer(ip: String, port: UShort = LISTEN_PORT) {
        try {
            uniffi.terralink_core.registerExternalPeer(ip, port)
        } catch (e: Exception) {
            Log.w(TAG, "registerExternalPeer($ip) failed: ${describe(e)}")
        }
    }

    fun peerName(id: String): String = _peers.value[id]?.displayName
        ?: _known.value.firstOrNull { it.peerId == id }?.displayName?.ifBlank { null }
        ?: "Peer ${id.take(6)}"

    fun knownPeer(id: String): SavedPeerRecord? = _known.value.firstOrNull { it.peerId == id }

    // ---------------------------------------------------------------- known devices & anti-spam

    /** Reloads the known-devices list (only on events that can change it, never polled). */
    fun refreshKnown() {
        if (!_running.value) return
        scope.launch { _known.value = uniffi.terralink_core.getKnownPeers() }
    }

    fun setTrustedOnly(enabled: Boolean) {
        uniffi.terralink_core.setTrustedOnlyMode(enabled)
        _trustedOnly.value = uniffi.terralink_core.getTrustedOnlyMode()
    }

    fun setTrusted(peerId: String, trusted: Boolean) = guarded("update trust") {
        uniffi.terralink_core.setPeerTrusted(peerId, trusted)
    }

    fun setBlocked(peerId: String, blocked: Boolean) = guarded(if (blocked) "block" else "unblock") {
        uniffi.terralink_core.setPeerBlocked(peerId, blocked)
        if (blocked) _peers.update { it - peerId }
        refreshUnread()
    }

    private fun guarded(what: String, action: () -> Unit) {
        try {
            action()
        } catch (e: Exception) {
            _error.value = "Could not $what: ${describe(e)}"
        }
        refreshKnown()
    }

    private fun channelKey(m: ChatMessage): String = when {
        // Group messages have no recipient either: check the group before the Emergency Channel.
        m.groupId != null -> Channel.Group(m.groupId!!).key
        m.recipientId == null -> Channel.Emergency.key
        m.isOutgoing -> m.recipientId!!
        else -> m.senderId
    }

    // ---------------------------------------------------------------- groups

    /** Reloads the groups and their latest messages (for the previews in the conversation list). */
    private fun refreshGroups() {
        val list = uniffi.terralink_core.listGroups()
        _groups.value = list.associateBy { it.groupId }
        list.forEach { loadChannel(Channel.Group(it.groupId)) }
    }

    fun groupName(groupId: String): String = _groups.value[groupId]?.name?.ifBlank { null } ?: "Group"

    /** A group call's participant or a group member, by name; "You" for this device. */
    fun memberName(peerId: String, groupId: String? = null): String {
        if (peerId == _identity.value?.peerId) return "You"
        val member = groupId?.let { _groups.value[it] }?.members?.firstOrNull { it.peerId == peerId }
        return _peers.value[peerId]?.displayName ?: member?.displayName?.ifBlank { null } ?: peerName(peerId)
    }

    private fun upsertGroup(g: GroupInfo) {
        val isNew = g.groupId !in _groups.value
        _groups.update { it + (g.groupId to g) }
        if (isNew) loadChannel(Channel.Group(g.groupId))
    }

    /** Members must be trusted peers (the core refuses others). Returns the new group, or null on error. */
    fun createGroup(name: String, memberIds: List<String>): GroupInfo? =
        groupAction("create the group") { uniffi.terralink_core.createGroup(name.trim().take(64), memberIds) }

    fun addGroupMembers(groupId: String, memberIds: List<String>): GroupInfo? =
        groupAction("add members") { uniffi.terralink_core.addGroupMembers(groupId, memberIds) }

    fun removeGroupMember(groupId: String, peerId: String): GroupInfo? =
        groupAction("remove ${memberName(peerId, groupId)}") { uniffi.terralink_core.removeGroupMember(groupId, peerId) }

    fun renameGroup(groupId: String, name: String): GroupInfo? =
        groupAction("rename the group") { uniffi.terralink_core.renameGroup(groupId, name.trim().take(64)) }

    /** Leaves the group (the admin leaving ends it for everyone); its history stays, read-only. */
    fun leaveGroup(groupId: String): Boolean = try {
        uniffi.terralink_core.leaveGroup(groupId)
        true
    } catch (e: Exception) {
        _error.value = groupError(e, "Could not leave the group")
        false
    }

    /**
     * Leaves the group if still in it (its creator ends it for everyone), then removes it and its
     * messages from this device. Works with the creator gone.
     */
    fun deleteGroup(groupId: String) {
        if (!_running.value) return
        val key = Channel.Group(groupId).key
        VoicePlayer.stop()
        Notifications.cancelMessages(app, key)
        scope.launch {
            try {
                uniffi.terralink_core.deleteGroup(groupId)
            } catch (e: TerraLinkException.GroupNotFound) {
                // Already gone: only the list still had it.
            } catch (e: Exception) {
                _error.value = groupError(e, "Could not delete the group")
                return@launch
            }
            _groups.update { it - groupId }
            _messages.update { it - key }
            _hasEarlier.update { it - key }
            refreshUnread()
        }
    }

    private fun groupAction(what: String, action: () -> GroupInfo): GroupInfo? = try {
        action().also(::upsertGroup)
    } catch (e: Exception) {
        _error.value = groupError(e, "Could not $what")
        null
    }

    /** The group errors read as a sentence on their own; anything else follows `failed` ("Could not …: why"). */
    private fun groupError(e: Exception, failed: String): String = when (e) {
        is TerraLinkException.NotGroupAdmin, is TerraLinkException.GroupNotFound, is TerraLinkException.GroupFull ->
            describe(e).replaceFirstChar { it.uppercase() }
        else -> "$failed: ${describe(e)}"
    }

    // ---------------------------------------------------------------- calls

    fun placeCall(peerId: String, mode: CallMode) {
        try {
            uniffi.terralink_core.startCall(peerId, mode)
        } catch (e: Exception) {
            _error.value = "Call failed: ${describe(e)}"
        }
    }

    /** Calls the group's reachable members (up to 5); this device hosts and mixes. */
    fun placeGroupCall(groupId: String, mode: CallMode) {
        try {
            uniffi.terralink_core.startGroupCall(groupId, mode)
        } catch (e: Exception) {
            _error.value = groupError(e, "Group call failed")
        }
    }

    /** The call screen's title: the group for a group call, else the other device. */
    fun callTitle(c: ActiveCall): String = c.groupId?.let(::groupName) ?: peerName(c.peerId)

    fun acceptCall() {
        // Answer can arrive twice (in-app button + notification action); only the first one counts.
        if (_call.value?.state != CallState.RINGING_INCOMING) return
        try {
            uniffi.terralink_core.acceptCall()
        } catch (e: TerraLinkException.NoActiveCall) {
            // Already answered or the caller hung up meanwhile.
        } catch (e: Exception) {
            _error.value = "Could not answer: ${describe(e)}"
        }
    }

    fun declineCall() = uniffi.terralink_core.rejectCall()

    fun hangUp() = uniffi.terralink_core.endCall()

    fun setPtt(active: Boolean) {
        val c = _call.value ?: return
        if (c.mode != CallMode.PUSH_TO_TALK || c.state != CallState.CONNECTED || _pttActive.value == active) return
        _pttActive.value = active
        uniffi.terralink_core.setPttTransmitting(active)
    }

    fun setMuted(m: Boolean) {
        _muted.value = m
        uniffi.terralink_core.setMicMuted(m)
    }

    fun setSpeaker(on: Boolean) {
        _speaker.value = on
        callAudio.setSpeaker(on)
    }

    // ---------------------------------------------------------------- core events

    private object EventBridge : NodeEventHandler {
        override fun onPeerUpserted(peer: PeerInfo) {
            val isNew = peer.peerId !in _peers.value
            _peers.update { it + (peer.peerId to peer) }
            if (isNew && _known.value.none { it.peerId == peer.peerId }) refreshKnown()
        }

        override fun onPeerLost(peerId: String) {
            _peers.update { it - peerId }
            refreshKnown() // moves to "Known devices" with a fresh last-seen time
        }

        override fun onMessageReceived(message: ChatMessage) {
            KeepAwake.burst()
            val key = channelKey(message)
            addMessage(key, message)
            // Call-history entries only alert for calls the user missed; message requests
            // (strangers in trusted-only mode) never alert.
            val call = message.call
            if (message.isRequest) refreshKnown()
            val alerts = !message.isOutgoing && !message.isRequest &&
                (call == null || call.outcome == CallOutcome.MISSED)
            if (alerts) {
                // On screen it is read at once; otherwise the core's count goes up.
                if (uiVisible && openChannelKey == key) markSeen(key) else refreshUnread()
                if (!uiVisible) {
                    Notifications.showMessage(app, key, message, message.groupId?.let(::groupName))
                }
            }
        }

        override fun onMessageStatus(messageId: String, status: DeliveryStatus) =
            changeMessage(messageId) { it.copy(status = status) }

        override fun onGroupReceipts(messageId: String, receipts: GroupReceipts) =
            changeMessage(messageId) { it.copy(receipts = receipts) }

        private fun changeMessage(id: String, change: (ChatMessage) -> ChatMessage) {
            _messages.update { all ->
                all.mapValues { (_, list) ->
                    if (list.none { it.messageId == id }) list else list.map { if (it.messageId == id) change(it) else it }
                }
            }
        }

        override fun onCallStateChanged(peerId: String, state: CallState, mode: CallMode, groupId: String?) {
            KeepAwake.burst()
            when (state) {
                CallState.RINGING_INCOMING, CallState.RINGING_OUTGOING, CallState.RINGING_REMOTE -> {
                    _call.value = ActiveCall(peerId, state, mode, groupId)
                    scope.launch(Dispatchers.Main) { VoicePlayer.stop() }
                    // The caller hears the other phone ringing.
                    if (state == CallState.RINGING_REMOTE) ringback.start()
                    if (state == CallState.RINGING_INCOMING) {
                        // On screen: ring in-app. In background: the insistent notification rings.
                        // A group call names the group, then its host: "Hiking · Ana".
                        val caller = if (groupId != null) "${groupName(groupId)} · ${peerName(peerId)}" else peerName(peerId)
                        if (uiVisible) ringer.start() else Notifications.showIncomingCall(app, caller, mode, groupId != null)
                    }
                }
                CallState.CONNECTED -> {
                    AlertCenter.callConnected()
                    ringer.stop()
                    ringback.stop()
                    _call.value = ActiveCall(peerId, state, mode, groupId)
                    Notifications.cancelIncomingCall(app)
                    _muted.value = false
                    _pttActive.value = false
                    // Walkie-talkie defaults to loudspeaker, phone calls to the earpiece.
                    _speaker.value = mode == CallMode.PUSH_TO_TALK
                    if (!callAudio.start(_speaker.value)) {
                        _error.value = "Audio unavailable (microphone permission?)"
                    }
                    statsJob?.cancel()
                    statsJob = scope.launch {
                        while (isActive) {
                            _stats.value = uniffi.terralink_core.getCallStats()
                            delay(1000)
                        }
                    }
                }
                CallState.ENDED, CallState.REJECTED -> {
                    ringer.stop()
                    ringback.stop()
                    Notifications.cancelIncomingCall(app)
                    statsJob?.cancel()
                    callAudio.stop()
                    _call.value = null
                    _stats.value = null
                    _participants.value = emptyList()
                    _talking.value = emptySet()
                    _pttActive.value = false
                }
            }
        }

        /** `peerId` is whoever is talking: the other device, or in a group walkie-talkie any member. */
        override fun onRemotePtt(peerId: String, talking: Boolean) {
            _talking.update { if (talking) it + peerId else it - peerId }
        }

        override fun onCallParticipants(participants: List<String>) {
            _participants.value = participants
            // Someone who left the call can't still be talking.
            _talking.update { it intersect participants.toSet() }
        }

        override fun onGroupUpdated(group: GroupInfo) {
            upsertGroup(group)
        }

        /** This device left or was removed: the group stays, marked left, with its history. */
        override fun onGroupRemoved(groupId: String) {
            scope.launch {
                val g = uniffi.terralink_core.getGroup(groupId)
                if (g != null) _groups.update { it + (groupId to g) } else _groups.update { it - groupId }
                refreshUnread()
            }
        }

        override fun onAlert(alert: LoudAlert) = AlertCenter.onAlert(alert)
        override fun onRingState(peerId: String, state: AlertState) = AlertCenter.onRingState(peerId, state)
        override fun onSosChanged() = AlertCenter.onSosChanged()
    }
}

fun describe(e: Throwable): String = when (e) {
    is TerraLinkException.NetworkFailure -> "network unavailable (port ${NodeRepository.LISTEN_PORT} busy?)"
    is TerraLinkException.CryptoFailure -> "secure session could not be established"
    is TerraLinkException.PeerNotFound -> "peer not reachable"
    is TerraLinkException.PeerNotDirect -> "calls reach up to 3 hops, and every device on the way needs TerraLink 0.7.0 or later"
    is TerraLinkException.VoiceNeedsWifi -> "voice calls need Wi-Fi or Bluetooth (TerraLink 0.6.0 or later on both devices)"
    is TerraLinkException.TooLongForLora -> "messages over LoRa must be 1,000 characters or shorter"
    is TerraLinkException.CallInProgress -> "another call is in progress"
    is TerraLinkException.NoActiveCall -> "no active call"
    is TerraLinkException.InvalidInput -> "invalid input"
    is TerraLinkException.NotRunning -> "the radio is not running"
    is TerraLinkException.StorageFailure -> "storage failure"
    is TerraLinkException.AudioCodecFailure -> "audio codec failure"
    is TerraLinkException.AlreadyRunning -> "already running"
    is TerraLinkException.NotGroupAdmin -> "only the group's creator can do that"
    is TerraLinkException.GroupNotFound -> "this group no longer exists here"
    is TerraLinkException.GroupFull -> "groups hold up to 32 people"
    is TerraLinkException.PeerNeedsUpdate -> "the other device needs a newer version of TerraLink"
    is TerraLinkException.PeerNeedsAlerts -> "the other device needs TerraLink 1.1.0 or later"
    is TerraLinkException.NoTrustedPeers -> "trust someone first"
    else -> e.message ?: e.javaClass.simpleName
}
