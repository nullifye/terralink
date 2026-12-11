// TerraLink real-time audio C ABI.
//
// Called directly from the platform audio callback threads (AAudio / CoreAudio).
// Both functions are lock-free on the fast path, never allocate, and accept any
// frame count: the core re-frames into 20 ms / 320-sample Opus frames internally.
// Format: 16 kHz, 16-bit signed, mono, native endian.
#ifndef TERRALINK_AUDIO_H
#define TERRALINK_AUDIO_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/// Push captured microphone samples. Ignored when no call is active.
void terralink_audio_write_capture(const int16_t *samples, size_t frames);

/// Fill `out` with `frames` playback samples (silence when no call is active).
void terralink_audio_read_playback(int16_t *out, size_t frames);

#ifdef __cplusplus
}
#endif

#endif
