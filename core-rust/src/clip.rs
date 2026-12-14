//! Voice messages: a recorded clip encoded with Opus for sending, and decoded for playback.
//!
//! A clip is 16 kHz mono speech in 20 ms Opus frames at `CLIP_BITRATE`, stored as
//! `[version 1][u16 frame count][u8 length, frame]…`: a minute is about 93 KB. It travels in
//! parts (`CLIP_PART_BYTES`), so a part fits any link's frame with room to spare.

use crate::audio::{FRAME_SAMPLES, MAX_OPUS_BYTES, SAMPLE_RATE};
use audiopus::{
    coder::{Decoder, Encoder},
    packet::Packet,
    Application, Bitrate, Channels, MutSignals, SampleRate,
};

/// Speech at 12 kbps: clear on a phone speaker, and a minute is under 100 KB.
pub const CLIP_BITRATE: i32 = 12_000;
pub const MAX_CLIP_MS: u32 = 60_000;
pub const MIN_CLIP_MS: u32 = 500;
/// A clip travels in parts of at most this many bytes.
pub const CLIP_PART_BYTES: usize = 16 * 1024;
/// The most parts a clip can have (a full minute at `CLIP_BITRATE` takes 6).
pub const MAX_CLIP_PARTS: usize = 12;
/// Bars in a clip's waveform.
pub const WAVEFORM_BARS: usize = 40;
const VERSION: u8 = 1;
const FRAME_MS: u32 = 20;

pub struct EncodedClip {
    pub data: Vec<u8>,
    pub duration_ms: u32,
    /// `WAVEFORM_BARS` loudness levels, 0–255, relative to the loudest.
    pub waveform: Vec<u8>,
}

/// Encodes 16 kHz mono PCM; None when it is shorter than `MIN_CLIP_MS`, longer than
/// `MAX_CLIP_MS`, or Opus failed.
pub fn encode(pcm: &[i16]) -> Option<EncodedClip> {
    let duration_ms = (pcm.len() as u64 * 1000 / u64::from(SAMPLE_RATE)) as u32;
    if !(MIN_CLIP_MS..=MAX_CLIP_MS + FRAME_MS).contains(&duration_ms) {
        return None;
    }
    let mut enc = Encoder::new(SampleRate::Hz16000, Channels::Mono, Application::Voip).ok()?;
    enc.set_bitrate(Bitrate::BitsPerSecond(CLIP_BITRATE)).ok()?;
    let frames = pcm.len().div_ceil(FRAME_SAMPLES);
    let mut data = Vec::with_capacity(3 + frames * (CLIP_BITRATE as usize / 8 / 50 + 2));
    data.push(VERSION);
    data.extend_from_slice(&(frames as u16).to_be_bytes());
    let mut frame = [0i16; FRAME_SAMPLES];
    let mut out = [0u8; MAX_OPUS_BYTES];
    for chunk in pcm.chunks(FRAME_SAMPLES) {
        frame.fill(0);
        frame[..chunk.len()].copy_from_slice(chunk);
        let n = enc.encode(&frame, &mut out).ok().filter(|n| *n > 0 && *n <= MAX_OPUS_BYTES)?;
        data.push(n as u8);
        data.extend_from_slice(&out[..n]);
    }
    Some(EncodedClip { data, duration_ms: duration_ms.min(MAX_CLIP_MS), waveform: waveform(pcm) })
}

/// Decodes a clip to 16 kHz mono PCM; None when it is malformed.
pub fn decode(data: &[u8]) -> Option<Vec<i16>> {
    let frames = frame_count(data)?;
    let mut dec = Decoder::new(SampleRate::Hz16000, Channels::Mono).ok()?;
    let mut pcm = vec![0i16; frames * FRAME_SAMPLES];
    let mut pos = 3;
    for out in pcm.chunks_mut(FRAME_SAMPLES) {
        let n = *data.get(pos)? as usize;
        let opus = data.get(pos + 1..pos + 1 + n)?;
        pos += 1 + n;
        let packet = Packet::try_from(opus).ok()?;
        let signals = MutSignals::try_from(out).ok()?;
        dec.decode(Some(packet), signals, false).ok()?;
    }
    Some(pcm)
}

/// The number of frames a well-formed clip holds; None when the layout is wrong.
pub fn frame_count(data: &[u8]) -> Option<usize> {
    if data.len() < 3 || data[0] != VERSION {
        return None;
    }
    let frames = usize::from(u16::from_be_bytes([data[1], data[2]]));
    if frames == 0 || frames as u32 * FRAME_MS > MAX_CLIP_MS + FRAME_MS {
        return None;
    }
    let mut pos = 3;
    for _ in 0..frames {
        let n = *data.get(pos)? as usize;
        if n == 0 || n > MAX_OPUS_BYTES {
            return None;
        }
        pos += 1 + n;
    }
    (pos == data.len()).then_some(frames)
}

/// The clip's length from its frame count.
pub fn duration_ms(data: &[u8]) -> Option<u32> {
    frame_count(data).map(|f| (f as u32 * FRAME_MS).min(MAX_CLIP_MS))
}

/// Loudness per bar (RMS), scaled so the loudest bar is 255.
fn waveform(pcm: &[i16]) -> Vec<u8> {
    let per = pcm.len().div_ceil(WAVEFORM_BARS).max(1);
    let rms: Vec<f32> = pcm
        .chunks(per)
        .map(|c| (c.iter().map(|&s| f32::from(s).powi(2)).sum::<f32>() / c.len() as f32).sqrt())
        .collect();
    let peak = rms.iter().cloned().fold(1.0f32, f32::max);
    let mut bars: Vec<u8> = rms.iter().map(|r| (r / peak * 255.0).round().clamp(0.0, 255.0) as u8).collect();
    bars.resize(WAVEFORM_BARS, 0);
    bars
}

/// Splits clip bytes into parts for sending.
pub fn parts(data: &[u8]) -> Vec<&[u8]> {
    data.chunks(CLIP_PART_BYTES).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(ms: u32) -> Vec<i16> {
        let n = (SAMPLE_RATE * ms / 1000) as usize;
        (0..n).map(|i| ((i as f32 * 0.12).sin() * 8000.0 * ((i / 1600) % 2) as f32) as i16).collect()
    }

    #[test]
    fn a_clip_round_trips_and_has_a_waveform() {
        let pcm = tone(3000);
        let c = encode(&pcm).unwrap();
        assert_eq!(c.duration_ms, 3000);
        assert_eq!(duration_ms(&c.data), Some(3000));
        assert_eq!(c.waveform.len(), WAVEFORM_BARS);
        assert_eq!(c.waveform.iter().copied().max(), Some(255));
        assert!(c.waveform.contains(&0), "the silent stretches show as low bars");
        // About 12 kbps: 3 s is roughly 4.5 KB.
        assert!(c.data.len() < 6000, "{} bytes", c.data.len());
        let out = decode(&c.data).unwrap();
        assert_eq!(out.len(), 150 * FRAME_SAMPLES);
        assert!(out.iter().any(|&s| s.unsigned_abs() > 1000), "the tone comes back");
    }

    #[test]
    fn length_limits_and_malformed_clips() {
        assert!(encode(&tone(400)).is_none(), "too short");
        assert!(encode(&tone(61_000)).is_none(), "too long");
        let full = encode(&tone(60_000)).unwrap();
        assert!(full.data.len() <= MAX_CLIP_PARTS * CLIP_PART_BYTES);
        assert!(parts(&full.data).len() <= 7);
        let c = encode(&tone(1000)).unwrap();
        assert!(decode(&c.data[..c.data.len() - 1]).is_none());
        let mut extra = c.data.clone();
        extra.push(1);
        assert!(frame_count(&extra).is_none());
        assert!(decode(&[2, 0, 1, 1, 0]).is_none());
    }
}
