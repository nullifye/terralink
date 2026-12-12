// AAudio <-> Rust real-time bridge.
//
// The data callbacks forward whatever frame count AAudio delivers straight to the
// Rust C ABI (terralink_audio_write_capture / terralink_audio_read_playback), which
// re-frames to 20 ms Opus frames internally. No allocation, no locks, no JNI on the
// audio threads. The Rust symbols are resolved with dlsym from the already-loaded
// libterralink_core.so so this library builds independently of the Rust output.
#include <aaudio/AAudio.h>
#include <android/log.h>
#include <dlfcn.h>
#include <jni.h>
#include <pthread.h>
#include <unistd.h>

#include <atomic>
#include <cstdint>
#include <cstring>

#define LOG_TAG "TerraLinkAudio"
#define LOGI(...) __android_log_print(ANDROID_LOG_INFO, LOG_TAG, __VA_ARGS__)
#define LOGW(...) __android_log_print(ANDROID_LOG_WARN, LOG_TAG, __VA_ARGS__)

using WriteCaptureFn = void (*)(const int16_t*, size_t);
using ReadPlaybackFn = void (*)(int16_t*, size_t);

static WriteCaptureFn gWriteCapture = nullptr;
static ReadPlaybackFn gReadPlayback = nullptr;

static constexpr int32_t kSampleRate = 16000;

static pthread_mutex_t gLock = PTHREAD_MUTEX_INITIALIZER;
static AAudioStream* gInput = nullptr;
static AAudioStream* gOutput = nullptr;
static std::atomic<bool> gWanted{false};
static std::atomic<bool> gRestartPending{false};

static bool resolveRust() {
    if (gWriteCapture && gReadPlayback) return true;
    void* h = dlopen("libterralink_core.so", RTLD_NOW | RTLD_NOLOAD);
    if (!h) h = dlopen("libterralink_core.so", RTLD_NOW);
    if (!h) {
        LOGW("libterralink_core.so not loaded: %s", dlerror());
        return false;
    }
    gWriteCapture = reinterpret_cast<WriteCaptureFn>(dlsym(h, "terralink_audio_write_capture"));
    gReadPlayback = reinterpret_cast<ReadPlaybackFn>(dlsym(h, "terralink_audio_read_playback"));
    return gWriteCapture && gReadPlayback;
}

static aaudio_data_callback_result_t onCapture(AAudioStream*, void*, void* data, int32_t frames) {
    gWriteCapture(static_cast<const int16_t*>(data), static_cast<size_t>(frames));
    return AAUDIO_CALLBACK_RESULT_CONTINUE;
}

static aaudio_data_callback_result_t onPlayback(AAudioStream*, void*, void* data, int32_t frames) {
    gReadPlayback(static_cast<int16_t*>(data), static_cast<size_t>(frames));
    return AAUDIO_CALLBACK_RESULT_CONTINUE;
}

static void closeStreamsLocked() {
    if (gInput) {
        AAudioStream_requestStop(gInput);
        AAudioStream_close(gInput);
        gInput = nullptr;
    }
    if (gOutput) {
        AAudioStream_requestStop(gOutput);
        AAudioStream_close(gOutput);
        gOutput = nullptr;
    }
}

static void onError(AAudioStream*, void*, aaudio_result_t error);

static AAudioStream* openStream(aaudio_direction_t dir) {
    AAudioStreamBuilder* b = nullptr;
    if (AAudio_createStreamBuilder(&b) != AAUDIO_OK) return nullptr;
    AAudioStreamBuilder_setDirection(b, dir);
    AAudioStreamBuilder_setSampleRate(b, kSampleRate);
    AAudioStreamBuilder_setChannelCount(b, 1);
    AAudioStreamBuilder_setFormat(b, AAUDIO_FORMAT_PCM_I16);
    AAudioStreamBuilder_setSharingMode(b, AAUDIO_SHARING_MODE_SHARED);
    AAudioStreamBuilder_setPerformanceMode(b, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
    if (__builtin_available(android 28, *)) {
        if (dir == AAUDIO_DIRECTION_INPUT) {
            // Enables the platform echo canceller / noise suppressor for calls.
            AAudioStreamBuilder_setInputPreset(b, AAUDIO_INPUT_PRESET_VOICE_COMMUNICATION);
        } else {
            AAudioStreamBuilder_setUsage(b, AAUDIO_USAGE_VOICE_COMMUNICATION);
            AAudioStreamBuilder_setContentType(b, AAUDIO_CONTENT_TYPE_SPEECH);
        }
    }
    AAudioStreamBuilder_setDataCallback(b, dir == AAUDIO_DIRECTION_INPUT ? onCapture : onPlayback, nullptr);
    AAudioStreamBuilder_setErrorCallback(b, onError, nullptr);
    AAudioStream* s = nullptr;
    aaudio_result_t r = AAudioStreamBuilder_openStream(b, &s);
    AAudioStreamBuilder_delete(b);
    if (r != AAUDIO_OK) {
        LOGW("openStream(%d) failed: %s", dir, AAudio_convertResultToText(r));
        return nullptr;
    }
    LOGI("stream dir=%d rate=%d burst=%d", dir, AAudioStream_getSampleRate(s), AAudioStream_getFramesPerBurst(s));
    return s;
}

static bool startStreamsLocked() {
    closeStreamsLocked();
    gOutput = openStream(AAUDIO_DIRECTION_OUTPUT);
    gInput = openStream(AAUDIO_DIRECTION_INPUT);
    if (gOutput) AAudioStream_requestStart(gOutput);
    if (gInput) AAudioStream_requestStart(gInput);
    return gInput != nullptr && gOutput != nullptr;
}

static void* restartThread(void*) {
    usleep(150 * 1000);
    pthread_mutex_lock(&gLock);
    if (gWanted.load()) {
        LOGI("restarting audio streams after device change");
        startStreamsLocked();
    }
    pthread_mutex_unlock(&gLock);
    gRestartPending.store(false);
    return nullptr;
}

// Called e.g. when a headset is plugged in: streams must be reopened off the callback thread.
static void onError(AAudioStream*, void*, aaudio_result_t error) {
    if (error != AAUDIO_ERROR_DISCONNECTED || !gWanted.load()) return;
    bool expected = false;
    if (!gRestartPending.compare_exchange_strong(expected, true)) return;
    pthread_t t;
    if (pthread_create(&t, nullptr, restartThread, nullptr) == 0) {
        pthread_detach(t);
    } else {
        gRestartPending.store(false);
    }
}

extern "C" JNIEXPORT jboolean JNICALL
Java_my_rfhn_app_terralink_audio_NativeAudio_start(JNIEnv*, jobject) {
    if (!resolveRust()) return JNI_FALSE;
    pthread_mutex_lock(&gLock);
    gWanted.store(true);
    bool ok = startStreamsLocked();
    pthread_mutex_unlock(&gLock);
    return ok ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT void JNICALL
Java_my_rfhn_app_terralink_audio_NativeAudio_stop(JNIEnv*, jobject) {
    pthread_mutex_lock(&gLock);
    gWanted.store(false);
    closeStreamsLocked();
    pthread_mutex_unlock(&gLock);
}
