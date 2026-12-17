package my.rfhn.app.terralink.net

import android.annotation.SuppressLint
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.wifi.p2p.WifiP2pConfig
import android.net.wifi.p2p.WifiP2pDevice
import android.net.wifi.p2p.WifiP2pManager
import android.os.Build
import android.os.Looper
import android.util.Log
import androidx.core.content.ContextCompat
import my.rfhn.app.terralink.core.NodeRepository
import my.rfhn.app.terralink.quickshare.QuickShareWifi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import java.security.SecureRandom

enum class P2pRole { NONE, HOST, CLIENT }

data class P2pState(
    val supported: Boolean = true,
    val role: P2pRole = P2pRole.NONE,
    val networkName: String? = null,
    val passphrase: String? = null,
    val ownerAddress: String? = null,
    val discovering: Boolean = false,
    val devices: List<WifiP2pDevice> = emptyList(),
    val message: String? = null,
)

/**
 * Wi-Fi Direct group host/join. A hosted group is also a normal WPA2 network
 * ("DIRECT-TL-xxxx" + passphrase) that Macs and other phones can join from their
 * regular Wi-Fi menu; TerraLink then discovers peers on it automatically.
 */
class WifiDirect(private val context: Context, private val onChanged: () -> Unit) {
    private val manager = context.getSystemService(Context.WIFI_P2P_SERVICE) as? WifiP2pManager
    private var channel: WifiP2pManager.Channel? = null
    private var receiverRegistered = false
    private val _state = MutableStateFlow(P2pState(supported = manager != null))
    val state: StateFlow<P2pState> = _state.asStateFlow()

    private fun ch(): WifiP2pManager.Channel? {
        val m = manager ?: return null
        if (channel == null) {
            channel = m.initialize(context, Looper.getMainLooper(), null)
            registerReceiver()
        }
        return channel
    }

    private val receiver = object : BroadcastReceiver() {
        @SuppressLint("MissingPermission")
        override fun onReceive(c: Context, intent: Intent) {
            when (intent.action) {
                WifiP2pManager.WIFI_P2P_PEERS_CHANGED_ACTION -> refreshPeers()
                WifiP2pManager.WIFI_P2P_CONNECTION_CHANGED_ACTION -> refreshConnection()
                WifiP2pManager.WIFI_P2P_DISCOVERY_CHANGED_ACTION -> {
                    // The system also ends discovery on its own (≈2 min); keep the UI in sync.
                    val started = intent.getIntExtra(WifiP2pManager.EXTRA_DISCOVERY_STATE, -1) ==
                        WifiP2pManager.WIFI_P2P_DISCOVERY_STARTED
                    _state.update { it.copy(discovering = started) }
                }
            }
        }
    }

    private fun registerReceiver() {
        if (receiverRegistered) return
        val filter = IntentFilter().apply {
            addAction(WifiP2pManager.WIFI_P2P_PEERS_CHANGED_ACTION)
            addAction(WifiP2pManager.WIFI_P2P_CONNECTION_CHANGED_ACTION)
            addAction(WifiP2pManager.WIFI_P2P_DISCOVERY_CHANGED_ACTION)
        }
        ContextCompat.registerReceiver(context, receiver, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
        receiverRegistered = true
    }

    private fun listener(what: String, onOk: () -> Unit = {}) = object : WifiP2pManager.ActionListener {
        override fun onSuccess() = onOk()
        override fun onFailure(reason: Int) {
            val why = when (reason) {
                WifiP2pManager.P2P_UNSUPPORTED -> "Wi-Fi Direct unsupported"
                WifiP2pManager.BUSY -> "Wi-Fi Direct busy — try again"
                else -> "error $reason"
            }
            Log.w("TerraLinkP2p", "$what failed: $why")
            _state.update { it.copy(message = "$what failed: $why", discovering = false) }
        }
    }

    @SuppressLint("MissingPermission")
    fun host() {
        val m = manager ?: return
        val c = ch() ?: return
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                val suffix = (1..4).map { "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"[SecureRandom().nextInt(32)] }.joinToString("")
                val pass = (1..10).map { "abcdefghijkmnpqrstuvwxyz23456789"[SecureRandom().nextInt(32)] }.joinToString("")
                val config = WifiP2pConfig.Builder()
                    .setNetworkName("DIRECT-TL-$suffix")
                    .setPassphrase(pass)
                    .enablePersistentMode(false)
                    .setGroupOperatingBand(WifiP2pConfig.GROUP_OWNER_BAND_2GHZ)
                    .build()
                m.createGroup(c, config, listener("Host group") { refreshConnection() })
            } else {
                m.createGroup(c, listener("Host group") { refreshConnection() })
            }
        } catch (e: SecurityException) {
            _state.update { it.copy(message = "Nearby-devices permission is required") }
        }
    }

    /** Reads the current group state (e.g. a group still hosted from an earlier session). */
    fun refresh() {
        if (ch() != null) refreshConnection()
    }

    fun stopDiscovery() {
        val m = manager ?: return
        val c = ch() ?: return
        _state.update { it.copy(discovering = false) }
        m.stopPeerDiscovery(c, listener("Stop search"))
    }

    fun leave() {
        val m = manager ?: return
        val c = ch() ?: return
        m.removeGroup(c, listener("Leave group") {
            _state.update { P2pState(supported = true) }
            onChanged()
        })
    }

    @SuppressLint("MissingPermission")
    fun discover() {
        val m = manager ?: return
        val c = ch() ?: return
        try {
            _state.update { it.copy(discovering = true, message = null) }
            m.discoverPeers(c, listener("Search"))
        } catch (e: SecurityException) {
            _state.update { it.copy(discovering = false, message = "Nearby-devices permission is required") }
        }
    }

    @SuppressLint("MissingPermission")
    fun connect(device: WifiP2pDevice) {
        val m = manager ?: return
        val c = ch() ?: return
        try {
            val cfg = WifiP2pConfig().apply { deviceAddress = device.deviceAddress }
            m.connect(c, cfg, listener("Join ${device.deviceName}"))
        } catch (e: SecurityException) {
            _state.update { it.copy(message = "Nearby-devices permission is required") }
        }
    }

    @SuppressLint("MissingPermission")
    private fun refreshPeers() {
        val m = manager ?: return
        val c = channel ?: return
        try {
            m.requestPeers(c) { list -> _state.update { it.copy(devices = list.deviceList.toList()) } }
        } catch (_: SecurityException) {
        }
    }

    @SuppressLint("MissingPermission")
    private fun refreshConnection() {
        // Quick Share's temporary network has nothing to do with chats.
        if (QuickShareWifi.active) return
        val m = manager ?: return
        val c = channel ?: return
        m.requestConnectionInfo(c) { info ->
            if (info == null || !info.groupFormed) {
                _state.update { it.copy(role = P2pRole.NONE, networkName = null, passphrase = null, ownerAddress = null) }
                onChanged()
                return@requestConnectionInfo
            }
            val owner = info.groupOwnerAddress?.hostAddress
            try {
                m.requestGroupInfo(c) { g ->
                    _state.update {
                        it.copy(
                            role = if (info.isGroupOwner) P2pRole.HOST else P2pRole.CLIENT,
                            networkName = g?.networkName,
                            passphrase = if (info.isGroupOwner) g?.passphrase else null,
                            ownerAddress = owner,
                            discovering = false,
                            message = null,
                        )
                    }
                    onChanged()
                }
            } catch (_: SecurityException) {
            }
            // As a client, bootstrap directly to the group owner in case multicast is filtered.
            if (!info.isGroupOwner && owner != null) {
                NodeRepository.addPeer(owner)
            }
        }
    }
}
