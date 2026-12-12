package my.rfhn.app.terralink.audio

import android.media.AudioManager
import android.media.ToneGenerator
import android.util.Log

/**
 * The tone a caller hears while the other phone rings: the standard ringback cadence, repeating
 * until [stop]. On the voice-call stream, so it follows the call volume.
 */
class Ringback {
    private var tone: ToneGenerator? = null

    @Synchronized
    fun start() {
        if (tone != null) return
        tone = try {
            ToneGenerator(AudioManager.STREAM_VOICE_CALL, 80).apply { startTone(ToneGenerator.TONE_SUP_RINGTONE) }
        } catch (e: RuntimeException) {
            // ToneGenerator throws when the audio system has no free tone resources.
            Log.w("TerraLinkRingback", "No ringback tone: ${e.message}")
            null
        }
    }

    @Synchronized
    fun stop() {
        tone?.run {
            stopTone()
            release()
        }
        tone = null
    }
}
