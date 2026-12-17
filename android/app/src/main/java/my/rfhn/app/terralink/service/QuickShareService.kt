package my.rfhn.app.terralink.service

import android.annotation.SuppressLint
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.text.format.Formatter
import android.util.Log
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import my.rfhn.app.terralink.quickshare.QuickShareModel
import my.rfhn.app.terralink.quickshare.ShareState
import my.rfhn.app.terralink.quickshare.ShareStep

/**
 * Keeps Quick Share going with the screen off: while this phone is visible to others, or files are
 * on their way. Separate from the radio's service, and it ends by itself.
 */
class QuickShareService : Service() {
    companion object {
        const val ACTION_STOP = "my.rfhn.app.terralink.SHARE_STOP"
        const val ACTION_ACCEPT = "my.rfhn.app.terralink.SHARE_ACCEPT"
        const val ACTION_DECLINE = "my.rfhn.app.terralink.SHARE_DECLINE"
        const val EXTRA_ID = "id"

        /** False when Android refuses a start from the background; the transfer goes on while it can. */
        fun start(ctx: Context): Boolean = runCatching {
            ContextCompat.startForegroundService(ctx, Intent(ctx, QuickShareService::class.java))
        }.onFailure { Log.w("QuickShare", "the service didn't start", it) }.isSuccess
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private var cpu: PowerManager.WakeLock? = null
    private var wifi: WifiManager.WifiLock? = null
    private var shown: Notice? = null

    /** What the notification says; `percent` is null when there is nothing to measure. */
    private data class Notice(val title: String, val text: String, val percent: Int?, val stop: String)

    override fun onBind(intent: Intent?): IBinder? = null

    @SuppressLint("WakelockTimeout") // Held for 10 minutes or one transfer, and let go in onDestroy.
    override fun onCreate() {
        super.onCreate()
        show(QuickShareModel.state.value)
        val power = getSystemService(Context.POWER_SERVICE) as PowerManager
        cpu = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "terralink:quickshare").apply { acquire() }
        val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
        @Suppress("DEPRECATION") // The replacement only works with the screen on.
        wifi = wm.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "terralink:quickshare").apply { acquire() }
        scope.launch {
            QuickShareModel.state.collect {
                if (!it.needsService) {
                    stopSelf()
                } else {
                    show(it)
                    delay(1_000) // Android drops notifications that change faster
                }
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> if (QuickShareModel.state.value.busy) QuickShareModel.cancel() else QuickShareModel.setReceiving(false)
            ACTION_ACCEPT -> QuickShareModel.answer(true, intent.getLongExtra(EXTRA_ID, -1).toULong())
            ACTION_DECLINE -> QuickShareModel.answer(false, intent.getLongExtra(EXTRA_ID, -1).toULong())
        }
        // After the app's process ended there is nothing to carry on with.
        return START_NOT_STICKY
    }

    private fun notice(s: ShareState): Notice {
        val t = s.transfer?.takeIf { it.active } ?: return Notice("Quick Share is on", "Visible to nearby devices as ${s.name}", null, "Turn off")
        val title = if (t.sending) "To ${t.device}" else "From ${t.device}"
        return when (t.step) {
            ShareStep.CONNECTING -> Notice(title, "Connecting…", null, "Cancel")
            ShareStep.MOVING -> Notice(
                title,
                "${Formatter.formatShortFileSize(this, t.doneBytes)} of ${Formatter.formatShortFileSize(this, t.total)}",
                t.percent, "Cancel",
            )
            else -> Notice(title, "Waiting for an answer…", null, "Cancel")
        }
    }

    private fun show(s: ShareState) {
        val n = notice(s)
        if (n == shown) return
        shown = n
        val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE else 0
        runCatching {
            ServiceCompat.startForeground(
                this, Notifications.ID_SHARE, Notifications.share(this, n.title, n.text, n.percent, n.stop), type,
            )
        }.onFailure { Log.w("QuickShare", "the service can't stay in the foreground", it) }
    }

    override fun onDestroy() {
        scope.cancel()
        cpu?.let { if (it.isHeld) it.release() }
        wifi?.let { if (it.isHeld) it.release() }
        super.onDestroy()
        QuickShareModel.serviceStopped()
    }
}
