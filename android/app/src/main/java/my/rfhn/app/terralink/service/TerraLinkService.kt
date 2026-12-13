package my.rfhn.app.terralink.service

import android.Manifest
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.util.Log
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import my.rfhn.app.terralink.ble.BleBeacon
import my.rfhn.app.terralink.ble.BleLinks
import my.rfhn.app.terralink.core.BatteryMonitor
import my.rfhn.app.terralink.core.NodeRepository
import my.rfhn.app.terralink.core.SoundMonitor
import my.rfhn.app.terralink.radio.LoraRadio
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch
import uniffi.terralink_core.CallState

/**
 * Keeps the radio node alive in the background (Foreground Service). Upgrades to the
 * microphone service type while a call is connected so audio survives screen-off.
 */
class TerraLinkService : Service() {
    companion object {
        const val ACTION_STOP = "my.rfhn.app.terralink.STOP"
        const val ACTION_DECLINE = "my.rfhn.app.terralink.DECLINE"

        fun start(ctx: Context) {
            ContextCompat.startForegroundService(ctx, Intent(ctx, TerraLinkService::class.java))
        }
    }

    private var multicastLock: WifiManager.MulticastLock? = null
    private var ble: BleBeacon? = null
    private var links: BleLinks? = null
    private var lora: LoraRadio? = null
    private var battery: BatteryMonitor? = null
    private var sound: SoundMonitor? = null
    private var jobs = mutableListOf<Job>()
    private var micType = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        promote(withMic = false, text = "Starting…")
        val wifi = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
        multicastLock = wifi.createMulticastLock("terralink-discovery").apply {
            setReferenceCounted(false)
            acquire()
        }
        if (!NodeRepository.startNodeIfNeeded()) {
            stopSelf()
            return
        }
        // Bluetooth-only messaging (Android 10+): L2CAP links when no IP path reaches a peer.
        links = if (BleLinks.supported) BleLinks(this) { psm -> ble?.setPsm(psm) } else null
        links?.let { uniffi.terralink_core.setLinkDelegate(it) }
        ble = BleBeacon(
            this,
            onAddress = { ip, port -> NodeRepository.addPeer(ip, port.toUShort()) },
            onRssi = { prefix, rssi -> NodeRepository.updateRssi(prefix, rssi) },
            onLinkCandidate = { prefix, device, psm, bothIp, coded -> links?.onSighting(prefix, device, psm, bothIp, coded) },
            onBluetoothState = { on ->
                if (on) links?.start() else links?.stop()
                NodeRepository.refreshConnectivity()
            },
        )
        links?.start()
        ble?.let { NodeRepository.setLongRangeSupported(it.longRangeSupported) }
        // A Meshtastic LoRa radio, when one was chosen in Settings.
        lora = LoraRadio(this).also {
            uniffi.terralink_core.setRadioDelegate(it)
            NodeRepository.lora = it
            it.start()
        }
        battery = BatteryMonitor(this, NodeRepository::setBattery).also { it.start() }
        sound = SoundMonitor(this, NodeRepository::setSound).also { it.start() }

        val scope = NodeRepository.scope
        jobs += scope.launch { NodeRepository.longRange.collectLatest { ble?.setLongRange(it) } }
        jobs += scope.launch {
            combine(NodeRepository.peers, NodeRepository.connectivity, NodeRepository.call) { p, c, call ->
                Triple(p.size, c, call)
            }.collectLatest { (count, conn, call) ->
                val withMic = call?.state == CallState.CONNECTED
                val text = when {
                    call?.state == CallState.CONNECTED && call.groupId != null -> "In group call · ${NodeRepository.callTitle(call)}"
                    call?.state == CallState.CONNECTED -> "In call with ${NodeRepository.callTitle(call)}"
                    else -> "${conn.mode} · $count peer${if (count == 1) "" else "s"} nearby"
                }
                promote(withMic, text)
                val id = NodeRepository.identity.value
                if (id != null) {
                    links?.ownPrefix = id.peerId.take(8)
                    ble?.update(conn.address, id.listenPort.toInt(), id.peerId)
                }
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_DECLINE -> NodeRepository.declineCall()
        }
        return START_STICKY
    }

    override fun onDestroy() {
        jobs.forEach { it.cancel() }
        ble?.stop()
        links?.shutdown()
        NodeRepository.lora = null
        lora?.shutdown()
        battery?.stop()
        sound?.stop()
        NodeRepository.stopNode()
        if (multicastLock?.isHeld == true) multicastLock?.release()
        super.onDestroy()
    }

    private fun promote(withMic: Boolean, text: String) {
        val notification = Notifications.radio(this, text)
        val micAllowed = withMic && ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) ==
            PackageManager.PERMISSION_GRANTED
        var type = 0
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            type = ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
            if (micAllowed) type = type or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
        }
        try {
            ServiceCompat.startForeground(this, Notifications.ID_RADIO, notification, type)
            micType = micAllowed
        } catch (e: Exception) {
            Log.w("TerraLink", "startForeground(type=$type) failed, retrying without microphone", e)
            if (micAllowed && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                runCatching {
                    ServiceCompat.startForeground(
                        this, Notifications.ID_RADIO, notification,
                        ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE,
                    )
                }
            }
        }
    }
}
