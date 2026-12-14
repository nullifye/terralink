package my.rfhn.app.terralink.audio

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.util.Log
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Voice messages are 16 kHz mono 16-bit PCM, 0.5–60 s (the core encodes and decodes them). */
object VoiceFormat {
    const val RATE = 16_000
    const val MIN_MS = 500L
    const val MAX_MS = 60_000L
    const val MAX_SAMPLES = (RATE * MAX_MS / 1000).toInt()
}

/**
 * Records one voice message from the microphone, on its own thread, up to [VoiceFormat.MAX_MS]
 * (it stops by itself there). [finish] returns the samples; [cancel] drops them.
 */
class VoiceRecorder private constructor(private val record: AudioRecord) {
    private val samples = ShortArray(VoiceFormat.MAX_SAMPLES)
    @Volatile private var count = 0
    @Volatile private var running = true
    private val thread = Thread({ capture() }, "terralink-voice-rec").apply { start() }

    /** How long has been recorded so far. */
    val elapsedMs: Long get() = count * 1000L / VoiceFormat.RATE

    val full: Boolean get() = count >= VoiceFormat.MAX_SAMPLES

    private fun capture() {
        val chunk = VoiceFormat.RATE / 10
        while (running && count < samples.size) {
            val n = record.read(samples, count, minOf(chunk, samples.size - count))
            if (n > 0) count += n else if (n < 0) break
        }
    }

    private fun stop() {
        running = false
        runCatching { record.stop() }
        runCatching { thread.join(1_000) }
        record.release()
    }

    fun finish(): ShortArray {
        stop()
        return samples.copyOf(count)
    }

    fun cancel() = stop()

    companion object {
        private const val TAG = "VoiceRecorder"

        fun allowed(ctx: Context) =
            ContextCompat.checkSelfPermission(ctx, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

        /** Null when the microphone can't be opened (no permission, or in use). */
        @SuppressLint("MissingPermission")
        fun start(ctx: Context): VoiceRecorder? {
            if (!allowed(ctx)) return null
            val min = AudioRecord.getMinBufferSize(VoiceFormat.RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
            if (min <= 0) return null
            val record = try {
                AudioRecord(
                    MediaRecorder.AudioSource.VOICE_COMMUNICATION, VoiceFormat.RATE,
                    AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(min, VoiceFormat.RATE / 2 * 2),
                )
            } catch (e: Exception) {
                Log.w(TAG, "AudioRecord failed", e)
                return null
            }
            if (record.state != AudioRecord.STATE_INITIALIZED) {
                record.release()
                return null
            }
            try {
                record.startRecording()
            } catch (e: Exception) {
                Log.w(TAG, "startRecording failed", e)
                record.release()
                return null
            }
            if (record.recordingState != AudioRecord.RECORDSTATE_RECORDING) {
                record.release()
                return null
            }
            return VoiceRecorder(record)
        }
    }
}

/** Plays voice messages, one at a time. */
object VoicePlayer {
    /** The clip being played or paused; [durationMs] is 0 while it is still loading. */
    data class State(val messageId: String, val playing: Boolean, val positionMs: Long, val durationMs: Long)

    private val _state = MutableStateFlow<State?>(null)
    val state: StateFlow<State?> = _state.asStateFlow()

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var job: Job? = null
    private var track: AudioTrack? = null

    /** Play, pause or resume the clip of this message (any other clip stops). */
    fun toggle(messageId: String, onError: (Throwable) -> Unit) {
        val s = _state.value
        val t = track
        if (s != null && s.messageId == messageId && t != null) {
            if (s.playing) {
                t.pause()
                _state.value = s.copy(playing = false)
            } else {
                t.play()
                _state.value = s.copy(playing = true)
            }
            return
        }
        if (s != null && s.messageId == messageId) return // still loading
        play(messageId, onError)
    }

    private fun play(messageId: String, onError: (Throwable) -> Unit) {
        stop()
        _state.value = State(messageId, true, 0, 0)
        job = scope.launch {
            val pcm = try {
                withContext(Dispatchers.IO) { uniffi.terralink_core.getVoiceClip(messageId).toShortArray() }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (_state.value?.messageId == messageId) _state.value = null
                onError(e)
                return@launch
            }
            if (_state.value?.messageId != messageId) return@launch
            val t = try {
                if (pcm.isEmpty()) error("empty clip")
                makeTrack(pcm)
            } catch (e: Exception) {
                _state.value = null
                onError(e)
                return@launch
            }
            track = t
            val frames = pcm.size
            val duration = frames * 1000L / VoiceFormat.RATE
            _state.value = State(messageId, true, 0, duration)
            t.play()
            try {
                while (isActive) {
                    delay(50)
                    val head = t.playbackHeadPosition
                    val s = _state.value ?: break
                    _state.value = s.copy(positionMs = (head * 1000L / VoiceFormat.RATE).coerceAtMost(duration))
                    if (head >= frames) break
                }
            } finally {
                if (track === t) {
                    track = null
                    _state.value = null
                }
                runCatching { t.stop() }
                t.release()
            }
        }
    }

    private fun makeTrack(pcm: ShortArray): AudioTrack {
        val t = AudioTrack.Builder()
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                    .build(),
            )
            .setAudioFormat(
                AudioFormat.Builder()
                    .setSampleRate(VoiceFormat.RATE)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .build(),
            )
            .setTransferMode(AudioTrack.MODE_STATIC)
            .setBufferSizeInBytes(pcm.size * 2)
            .build()
        t.write(pcm, 0, pcm.size)
        return t
    }

    /** Stops whatever is playing. */
    fun stop() {
        job?.cancel()
        job = null
        track?.let { t ->
            runCatching { t.pause() }
            track = null
        }
        _state.value = null
    }
}
