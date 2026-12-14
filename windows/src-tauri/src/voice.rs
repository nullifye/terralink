//! Voice messages: records the default microphone (16 kHz mono, through the call capture in
//! `audio.rs`) for up to 60 s, and turns a stored clip back into a WAV the webview plays.
//!
//! A cpal stream can't move between threads, so each recording runs on its own thread that
//! holds the stream until it is stopped or reaches the limit (then the UI hears "voice-limit").

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

/// The core's clip rate (16 kHz mono).
const RATE: u32 = 16_000;
/// The longest clip: 60 s.
const MAX_SECS: u64 = 60;
const MAX_SAMPLES: usize = MAX_SECS as usize * RATE as usize;
/// The shortest clip the core takes: 0.5 s.
pub const MIN_SAMPLES: usize = RATE as usize / 2;

/// A call is ringing or connected: no recording then (the call has the microphone).
static IN_CALL: AtomicBool = AtomicBool::new(false);
static RECORDING: Mutex<Option<Recording>> = Mutex::new(None);

struct Recording {
    stop: Sender<()>,
    samples: Arc<Mutex<Vec<i16>>>,
    thread: JoinHandle<()>,
}

impl Recording {
    /// Stops the microphone and hands back what was recorded.
    fn finish(self) -> Vec<i16> {
        let _ = self.stop.send(());
        let _ = self.thread.join();
        let mut samples = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *samples)
    }
}

/// Starts recording (a recording already running is discarded). Blocks while the microphone opens.
pub fn start(app: AppHandle) -> Result<(), String> {
    if IN_CALL.load(Ordering::Relaxed) {
        return Err("You can't record a voice message during a call".into());
    }
    let mut slot = RECORDING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = slot.take() {
        old.finish();
    }
    let samples = Arc::new(Mutex::new(Vec::with_capacity(MAX_SAMPLES)));
    let (stop, stopped) = channel::<()>();
    let (ready, opened) = channel::<Result<(), String>>();
    let buffer = samples.clone();
    let thread = thread::Builder::new()
        .name("terralink-voice".into())
        .spawn(move || {
            let stream = crate::audio::input_stream(move |block| {
                // Uncontended: the buffer is read only after this stream is dropped.
                if let Ok(mut b) = buffer.lock() {
                    let room = MAX_SAMPLES.saturating_sub(b.len());
                    b.extend_from_slice(&block[..block.len().min(room)]);
                }
            });
            let stream = match stream {
                Ok(s) => {
                    let _ = ready.send(Ok(()));
                    s
                }
                Err(e) => {
                    let _ = ready.send(Err(e));
                    return;
                }
            };
            let limit = stopped.recv_timeout(Duration::from_secs(MAX_SECS));
            drop(stream);
            if matches!(limit, Err(RecvTimeoutError::Timeout)) {
                let _ = app.emit("voice-limit", ());
            }
        })
        .map_err(|e| e.to_string())?;
    match opened.recv() {
        Ok(Ok(())) => {
            *slot = Some(Recording { stop, samples, thread });
            Ok(())
        }
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(format!("Microphone unavailable: {e}"))
        }
        Err(_) => {
            let _ = thread.join();
            Err("Microphone unavailable".into())
        }
    }
}

/// Stops recording; None when nothing was being recorded.
pub fn stop() -> Option<Vec<i16>> {
    let recording = RECORDING.lock().unwrap_or_else(|e| e.into_inner()).take()?;
    Some(recording.finish())
}

/// Stops recording and drops the clip; true if one was being recorded.
pub fn cancel() -> bool {
    stop().is_some()
}

/// Call state from the core. A connected call takes the microphone, so a recording stops.
pub fn call_changed(app: &AppHandle, active: bool, connected: bool) {
    IN_CALL.store(active, Ordering::Relaxed);
    if connected && cancel() {
        let _ = app.emit("voice-cancelled", ());
    }
}

/// A 16 kHz mono 16-bit WAV of `pcm`.
pub fn wav(pcm: &[i16]) -> Vec<u8> {
    let data_len = (pcm.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + pcm.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes()); // bytes per second
    out.extend_from_slice(&2u16.to_le_bytes()); // bytes per frame
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header() {
        let w = wav(&[1, -2, 3]);
        assert_eq!(w.len(), 44 + 6);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()), 36 + 6);
        assert_eq!(&w[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 16_000);
        assert_eq!(&w[36..40], b"data");
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()), 6);
        assert_eq!(i16::from_le_bytes([w[46], w[47]]), -2);
    }
}
