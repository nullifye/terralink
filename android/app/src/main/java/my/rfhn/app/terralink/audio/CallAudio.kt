package my.rfhn.app.terralink.audio

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Build
import android.os.PowerManager

/** JNI entry points of libterralink_audio (AAudio streams wired to the Rust core). */
object NativeAudio {
    init {
        System.loadLibrary("terralink_audio")
    }

    external fun start(): Boolean
    external fun stop()
}

/** Audio routing & focus for calls; the PCM itself never touches the JVM. */
class CallAudio(context: Context) {
    private val am = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val power = context.getSystemService(Context.POWER_SERVICE) as PowerManager
    private var focus: AudioFocusRequest? = null
    private var running = false
    private var inCall = false

    /** Turns the screen off while the phone is held to the ear (earpiece calls only). */
    private val proximity: PowerManager.WakeLock? =
        if (power.isWakeLockLevelSupported(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK)) {
            power.newWakeLock(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK, "terralink:proximity")
                .apply { setReferenceCounted(false) }
        } else {
            null
        }

    fun start(speaker: Boolean): Boolean {
        if (running) return true
        inCall = true
        am.mode = AudioManager.MODE_IN_COMMUNICATION
        val attrs = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
            .build()
        focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
            .setAudioAttributes(attrs)
            .build()
            .also { am.requestAudioFocus(it) }
        setSpeaker(speaker)
        running = NativeAudio.start()
        return running
    }

    fun stop() {
        if (!running && focus == null) return
        inCall = false
        NativeAudio.stop()
        running = false
        setSpeaker(false)
        focus?.let { am.abandonAudioFocusRequest(it) }
        focus = null
        am.mode = AudioManager.MODE_NORMAL
    }

    fun setSpeaker(on: Boolean) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            if (on) {
                am.availableCommunicationDevices
                    .firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
                    ?.let { am.setCommunicationDevice(it) }
            } else {
                am.clearCommunicationDevice()
            }
        } else {
            @Suppress("DEPRECATION")
            am.isSpeakerphoneOn = on
        }
        updateProximity(earpiece = inCall && !on)
    }

    private fun updateProximity(earpiece: Boolean) {
        val lock = proximity ?: return
        if (earpiece && !lock.isHeld) {
            lock.acquire(4 * 60 * 60 * 1000L) // safety timeout; released when the call ends
        } else if (!earpiece && lock.isHeld) {
            // Wait until the phone leaves the ear before turning the screen back on.
            lock.release(PowerManager.RELEASE_FLAG_WAIT_FOR_NO_PROXIMITY)
        }
    }
}
