package my.rfhn.app.terralink.service

import android.Manifest
import android.app.ForegroundServiceStartNotAllowedException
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
import my.rfhn.app.terralink.core.AlertCenter
import my.rfhn.app.terralink.core.NodeRepository
import my.rfhn.app.terralink.core.PowerPolicy
import my.rfhn.app.terralink.core.ServiceLog
import my.rfhn.app.terralink.core.SoundMonitor
import my.rfhn.app.terralink.core.StartCause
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
        const val ACTION_DECLINE = "my.rfhn.app.terralink.DECLINE"
        const val ACTION_SILENCE = "my.rfhn.app.terralink.SILENCE"
        const val EXTRA_PEER = "peer"
        const val EXTRA_ALERT = "alert"
        private const val EXTRA_CAUSE = "cause"

        /** Throws IllegalStateException when Android refuses a start from the background (12+). */
        fun start(ctx: Context, cause: StartCause) {
            // Opening the app is asking for the radio; every other cause needs that to be so already.
            if (cause == StartCause.APP) NodeRepository.setRadioWanted(true)
            ContextCompat.startForegroundService(
                ctx, Intent(ctx, TerraLinkService::class.java).putExtra(EXTRA_CAUSE, cause.name),
            )
        }

        /** "Stop radio & quit": stays off until the app is opened again. */
        fun quit(ctx: Context) {
            NodeRepository.setRadioWanted(false)
            RestartReceiver.cancelAll(ctx)
            ctx.stopService(Intent(ctx, TerraLinkService::class.java))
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
    /** The radio came up; false when the service had to stop again at once. */
    private var up = false
    private var startLogged = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        if (!promote(withMic = false, text = "Starting…")) {
            RestartReceiver.blocked(this, null)
            RestartReceiver.scheduleCheck(this)
            stopSelf()
            return
        }
        // Android can bring a stopped service back by itself; not after "Stop radio & quit".
        if (!NodeRepository.radioWanted) {
            stopSelf()
            return
        }
        Notifications.cancelRadioOff(this)
        RestartReceiver.scheduleCheck(this)
        val wifi = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
        multicastLock = wifi.createMulticastLock("terralink-discovery").apply {
            setReferenceCounted(false)
            acquire()
        }
        if (!NodeRepository.startNodeIfNeeded()) {
            ServiceLog.add("the radio could not start")
            stopSelf()
            return
        }
        up = true
        ServiceLog.serviceStarted()
        KeepAwake.start(this)
        // Bluetooth-only messaging (Android 10+): L2CAP links when no IP path reaches a peer.
        links = if (BleLinks.supported) BleLinks(this) { psm -> ble?.setPsm(psm) } else null
        links?.let { uniffi.terralink_core.setLinkDelegate(it) }
        ble = BleBeacon(
            this,
            onAddress = { ip, port -> NodeRepository.addPeer(ip, port.toUShort()) },
            onRssi = { prefix, rssi -> NodeRepository.updateRssi(prefix, rssi) },
            onLinkCandidate = { prefix, device, ad, bothIp, coded -> links?.onSighting(prefix, device, ad.psm, bothIp, coded, ad.pcLinks) },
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
            combine(NodeRepository.effectiveMode, NodeRepository.call, AlertCenter.sos) { mode, call, sos ->
                PowerPolicy.keepAwake(mode, inCall = call != null, sos = sos != null)
            }.collectLatest { KeepAwake.hold(it) }
        }
        jobs += scope.launch {
            combine(NodeRepository.peers, NodeRepository.connectivity, NodeRepository.call) { p, c, call ->
                Triple(p.size, c, call)
            }.collectLatest { (count, conn, call) ->
                val withMic = call?.state == CallState.CONNECTED
                val text = when {
                    call?.state == CallState.CONNECTED && call.groupId != null -> "In group call · ${NodeRepository.callTitle(call)}"
                    call?.state == CallState.CONNECTED -> "In call with ${NodeRepository.callTitle(call)}"
                    count == 0 -> "Looking for peers · ${conn.mode}"
                    else -> "Connected to $count peer${if (count == 1) "" else "s"} · ${conn.mode}"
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
        if (!up) return START_NOT_STICKY
        if (!startLogged) {
            startLogged = true
            // No intent: Android restarted the service after its process ended.
            val cause = intent?.getStringExtra(EXTRA_CAUSE)?.let { runCatching { StartCause.valueOf(it) }.getOrNull() }
            ServiceLog.add("started: ${(cause ?: StartCause.SYSTEM).label}, ${NodeRepository.effectiveMode.value.label}")
        }
        if (intent?.action == ACTION_DECLINE) NodeRepository.declineCall()
        if (intent?.action == ACTION_SILENCE) {
            val peer = intent.getStringExtra(EXTRA_PEER)
            val id = intent.getIntExtra(EXTRA_ALERT, 0)
            AlertCenter.alerts.value.firstOrNull { it.peerId == peer && it.id.toInt() == id }?.let(AlertCenter::silence)
        }
        return START_STICKY
    }

    /** Swiped from Recents. The service normally lives on; some phones kill the process right after. */
    override fun onTaskRemoved(rootIntent: Intent?) {
        if (up && NodeRepository.radioWanted) {
            ServiceLog.add("swiped from Recents")
            RestartReceiver.scheduleSwipeRestart(this)
        }
        super.onTaskRemoved(rootIntent)
    }

    override fun onDestroy() {
        if (up) ServiceLog.add("stopped ${if (NodeRepository.radioWanted) "unexpectedly" else "by you"} after ${ServiceLog.runningText()}")
        up = false
        ServiceLog.serviceStopped()
        jobs.forEach { it.cancel() }
        ble?.stop()
        links?.shutdown()
        NodeRepository.lora = null
        lora?.shutdown()
        battery?.stop()
        sound?.stop()
        NodeRepository.stopNode()
        KeepAwake.stop()
        if (multicastLock?.isHeld == true) multicastLock?.release()
        super.onDestroy()
    }

    /** False only when Android refuses to let the service run in the foreground (a background start, 12+). */
    private fun promote(withMic: Boolean, text: String): Boolean {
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
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && e is ForegroundServiceStartNotAllowedException) return false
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
        return true
    }
}
