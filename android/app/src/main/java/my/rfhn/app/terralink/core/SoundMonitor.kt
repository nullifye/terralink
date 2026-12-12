package my.rfhn.app.terralink.core

import android.app.NotificationManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioManager
import androidx.core.content.ContextCompat
import uniffi.terralink_core.SoundMode

/**
 * Forwards the alert mode (sound / vibrate / silent / Do Not Disturb) and ring volume — the
 * stream TerraLink's ringtone plays on — to the core, only when they change.
 */
class SoundMonitor(private val context: Context, private val onChange: (SoundMode, UByte) -> Unit) {
    private val audio = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val notifications = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    private var last: Pair<SoundMode, Int>? = null
    private var registered = false

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(c: Context, intent: Intent) = read()
    }

    fun start() {
        if (!registered) {
            val filter = IntentFilter().apply {
                addAction(AudioManager.RINGER_MODE_CHANGED_ACTION)
                addAction(NotificationManager.ACTION_INTERRUPTION_FILTER_CHANGED)
                addAction(VOLUME_CHANGED)
            }
            ContextCompat.registerReceiver(context, receiver, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
            registered = true
        }
        read()
    }

    fun stop() {
        if (registered) runCatching { context.unregisterReceiver(receiver) }
        registered = false
        last = null
    }

    private fun read() {
        val filter = notifications.currentInterruptionFilter
        val dnd = filter != NotificationManager.INTERRUPTION_FILTER_ALL &&
            filter != NotificationManager.INTERRUPTION_FILTER_UNKNOWN
        val mode = when {
            dnd -> SoundMode.DO_NOT_DISTURB
            else -> when (audio.ringerMode) {
                AudioManager.RINGER_MODE_NORMAL -> SoundMode.SOUND
                AudioManager.RINGER_MODE_VIBRATE -> SoundMode.VIBRATE
                AudioManager.RINGER_MODE_SILENT -> SoundMode.SILENT
                else -> SoundMode.UNKNOWN
            }
        }
        val max = audio.getStreamMaxVolume(AudioManager.STREAM_RING)
        val volume = if (max > 0) (audio.getStreamVolume(AudioManager.STREAM_RING) * 100 / max).coerceIn(0, 100) else 255
        val now = mode to volume
        if (now == last) return
        last = now
        onChange(mode, volume.toUByte())
    }

    private companion object {
        /** System broadcast sent on every stream volume change (not in the public SDK constants). */
        const val VOLUME_CHANGED = "android.media.VOLUME_CHANGED_ACTION"
    }
}
