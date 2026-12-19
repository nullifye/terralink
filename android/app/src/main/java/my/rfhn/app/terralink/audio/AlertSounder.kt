package my.rfhn.app.terralink.audio

import android.app.NotificationManager
import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.VibrationAttributes
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.util.Log
import uniffi.terralink_core.AlertKind
import uniffi.terralink_core.alertSound

/**
 * The sound of a Ring or an SOS. It plays as an alarm, which silent and vibrate mode leave alone and
 * Do Not Disturb normally lets through, at full volume and from the phone's own speaker even with
 * headphones connected. The alarm volume goes back to what it was afterwards.
 */
class AlertSounder(context: Context, private val onEnd: () -> Unit) {
    enum class Outcome {
        SOUNDING,
        /** Vibrating only: the phone may be at someone's ear. */
        IN_CALL,
        /** Android mutes every app in "Total silence". */
        TOTAL_SILENCE,
        /** Android didn't let the app make a sound or change the volume. */
        BLOCKED,
    }

    private val app = context.applicationContext
    private val am = app.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val nm = app.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    private val prefs = app.getSharedPreferences("alert_sound", Context.MODE_PRIVATE)
    private val main = Handler(Looper.getMainLooper())
    private val end = Runnable {
        stop()
        onEnd()
    }
    private val vibrator: Vibrator? =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            (app.getSystemService(Context.VIBRATOR_MANAGER_SERVICE) as? VibratorManager)?.defaultVibrator
        } else {
            @Suppress("DEPRECATION")
            app.getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator
        }
    private val attributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_ALARM)
        .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
        .build()
    private val focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_EXCLUSIVE)
        .setAudioAttributes(attributes)
        .build()
    private var track: AudioTrack? = null

    /** The last alert made a sound. */
    @Volatile var heard = false
        private set

    init {
        // The app was killed while an alert sounded.
        restoreVolume()
    }

    @Synchronized
    fun start(kind: AlertKind, forMs: Long, inCall: Boolean): Outcome {
        stop()
        heard = false
        main.postDelayed(end, forMs)
        vibrate()
        if (inCall) return Outcome.IN_CALL
        if (nm.currentInterruptionFilter == NotificationManager.INTERRUPTION_FILTER_NONE) return Outcome.TOTAL_SILENCE
        return try {
            val loud = raiseVolume()
            am.requestAudioFocus(focus)
            play(kind)
            heard = true
            if (loud) Outcome.SOUNDING else Outcome.BLOCKED
        } catch (e: RuntimeException) {
            Log.w(TAG, "can't sound", e)
            Outcome.BLOCKED
        }
    }

    @Synchronized
    fun stop() {
        main.removeCallbacks(end)
        vibrator?.cancel()
        track?.let { t ->
            runCatching { t.stop() }
            t.release()
            am.abandonAudioFocusRequest(focus)
        }
        track = null
        // Also when the sound itself failed after the volume went up.
        restoreVolume()
    }

    private fun play(kind: AlertKind) {
        val wav = alertSound(kind)
        val rate = wav[24].toInt().and(0xff) or (wav[25].toInt().and(0xff) shl 8)
        val bytes = wav.size - WAV_HEADER
        val t = AudioTrack.Builder()
            .setAudioAttributes(attributes)
            .setAudioFormat(
                AudioFormat.Builder().setSampleRate(rate).setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO).build(),
            )
            .setTransferMode(AudioTrack.MODE_STATIC)
            .setBufferSizeInBytes(bytes)
            .build()
        track = t
        t.write(wav, WAV_HEADER, bytes)
        t.setLoopPoints(0, bytes / 2, -1)
        am.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
            .firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
            ?.let { t.preferredDevice = it }
        t.play()
    }

    /** False when Android ignored the change: it does so without an error. */
    private fun raiseVolume(): Boolean {
        val max = am.getStreamMaxVolume(AudioManager.STREAM_ALARM)
        val now = am.getStreamVolume(AudioManager.STREAM_ALARM)
        if (now == max) return true
        // Saved first, so that a crash can't leave the alarm clock at full volume.
        prefs.edit().putInt(VOLUME_BEFORE, now).commit()
        am.setStreamVolume(AudioManager.STREAM_ALARM, max, 0)
        return am.getStreamVolume(AudioManager.STREAM_ALARM) == max
    }

    private fun restoreVolume() {
        val before = prefs.getInt(VOLUME_BEFORE, -1)
        if (before < 0) return
        runCatching { am.setStreamVolume(AudioManager.STREAM_ALARM, before, 0) }
            .onFailure { Log.w(TAG, "can't restore the alarm volume", it) }
        prefs.edit().remove(VOLUME_BEFORE).apply()
    }

    private fun vibrate() {
        val v = vibrator?.takeIf { it.hasVibrator() } ?: return
        val effect = VibrationEffect.createWaveform(longArrayOf(0, 800, 300), 0)
        if (Build.VERSION.SDK_INT >= 33) {
            v.vibrate(effect, VibrationAttributes.createForUsage(VibrationAttributes.USAGE_ALARM))
        } else {
            @Suppress("DEPRECATION")
            v.vibrate(effect, attributes)
        }
    }

    private companion object {
        const val TAG = "LoudAlert"
        const val WAV_HEADER = 44
        const val VOLUME_BEFORE = "volume_before"
    }
}
