//! Call audio: the default microphone and speaker (WASAPI on Windows) wired to the core's
//! real-time C ABI, which takes and gives 16 kHz mono. Devices run at their own rate (usually
//! 48 kHz), so samples are resampled on the audio threads without allocating or locking.
//! Also plays the ringback tone while the other device rings and the sound of a Ring or an SOS, and lends its microphone capture
//! to voice-message recording (see `voice.rs`).
//!
//! cpal streams can't move between threads, so they live on one control thread that this
//! module talks to over a channel.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::thread;

/// The core's audio rate.
const CORE_RATE: f64 = 16_000.0;
/// Samples moved per call into or out of the core (10 ms).
const BLOCK: usize = 160;

enum Cmd {
    Call(Sender<Result<(), String>>),
    Ringback,
    Stop,
    /// Apart from the rest, so that it doesn't end a call.
    Alert(Arc<Loop>, Sender<Result<(), String>>),
    AlertStop,
}

#[derive(Default)]
pub struct Audio {
    tx: Option<Sender<Cmd>>,
}

impl Audio {
    fn send(&mut self, cmd: Cmd) {
        let tx = self.tx.get_or_insert_with(|| {
            let (tx, rx) = channel::<Cmd>();
            thread::Builder::new()
                .name("terralink-audio".into())
                .spawn(move || {
                    let mut streams: Vec<Stream> = Vec::new();
                    let mut alert: Option<Stream> = None;
                    for cmd in rx {
                        if !matches!(cmd, Cmd::Alert(..) | Cmd::AlertStop) {
                            streams.clear();
                        }
                        match cmd {
                            Cmd::Alert(sound, reply) => {
                                drop(alert.take());
                                let r = output_stream(Source::Alert(sound)).map(|s| alert = Some(s));
                                let _ = reply.send(r);
                            }
                            Cmd::AlertStop => alert = None,
                            Cmd::Call(reply) => {
                                let r = call_streams().map(|s| streams = s);
                                let _ = reply.send(r);
                            }
                            Cmd::Ringback => {
                                if let Ok(s) = output_stream(Source::Ringback) {
                                    streams.push(s);
                                }
                            }
                            Cmd::Stop => {}
                        }
                    }
                })
                .expect("audio thread");
            tx
        });
        let _ = tx.send(cmd);
    }

    /// Microphone and speaker for a connected call.
    pub fn start(&mut self) -> Result<(), String> {
        let (reply, answer) = channel();
        self.send(Cmd::Call(reply));
        answer.recv().unwrap_or_else(|_| Err("the audio thread stopped".into()))
    }

    /// The tone a caller hears while the other device rings (425 Hz, 1 s on, 4 s off).
    pub fn ringback(&mut self) {
        self.send(Cmd::Ringback);
    }

    /// Repeats a 16-bit mono WAV from the core until `alert_stop`.
    pub fn alert(&mut self, wav: Vec<u8>, gain: f32) -> Result<(), String> {
        let sound = Loop::from_wav(&wav, gain).ok_or("no alert sound")?;
        let (reply, answer) = channel();
        self.send(Cmd::Alert(Arc::new(sound), reply));
        answer.recv().unwrap_or_else(|_| Err("the audio thread stopped".into()))
    }

    pub fn alert_stop(&mut self) {
        if self.tx.is_some() {
            self.send(Cmd::AlertStop);
        }
    }

    pub fn stop(&mut self) {
        if self.tx.is_some() {
            self.send(Cmd::Stop);
        }
    }
}

fn call_streams() -> Result<Vec<Stream>, String> {
    let out = output_stream(Source::Core)?;
    let input = input_stream(|block| {
        // SAFETY: `block` holds `block.len()` initialised samples.
        unsafe { terralink_core::terralink_audio_write_capture(block.as_ptr(), block.len()) };
    })?;
    Ok(vec![out, input])
}

#[derive(Clone)]
enum Source {
    Core,
    Ringback,
    Alert(Arc<Loop>),
}

/// A sound that repeats without a gap.
struct Loop {
    rate: f64,
    samples: Vec<f32>,
}

impl Loop {
    /// The core's WAVs have a 44-byte header.
    fn from_wav(wav: &[u8], gain: f32) -> Option<Self> {
        let rate = u32::from_le_bytes(wav.get(24..28)?.try_into().ok()?);
        let samples: Vec<f32> =
            wav.get(44..)?.chunks_exact(2).map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0 * gain).collect();
        (rate > 0 && !samples.is_empty()).then_some(Self { rate: rate.into(), samples })
    }

    /// The sample at `at` (in this sound's own samples), between its neighbours.
    fn at(&self, at: f64) -> f32 {
        let i = at as usize % self.samples.len();
        let (a, b) = (self.samples[i], self.samples[(i + 1) % self.samples.len()]);
        a + (b - a) * at.fract() as f32
    }
}

fn output_stream(source: Source) -> Result<Stream, String> {
    let device = cpal::default_host().default_output_device().ok_or("no speaker or headphones found")?;
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let stream = match format {
        SampleFormat::F32 => build_output::<f32>(&device, &config, source),
        SampleFormat::I16 => build_output::<i16>(&device, &config, source),
        SampleFormat::U16 => build_output::<u16>(&device, &config, source),
        other => return Err(format!("unsupported speaker format {other}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

/// The default microphone, downmixed and resampled to 16 kHz mono; `sink` gets 10 ms blocks on
/// the audio thread (it must not block). Used for calls and for recording voice messages.
pub fn input_stream(sink: impl FnMut(&[i16]) + Send + 'static) -> Result<Stream, String> {
    let device = cpal::default_host().default_input_device().ok_or("no microphone found")?;
    let supported = device.default_input_config().map_err(|e| e.to_string())?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let stream = match format {
        SampleFormat::F32 => build_input::<f32>(&device, &config, sink),
        SampleFormat::I16 => build_input::<i16>(&device, &config, sink),
        SampleFormat::U16 => build_input::<u16>(&device, &config, sink),
        other => return Err(format!("unsupported microphone format {other}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

/// Pulls 16 kHz samples from the core in blocks and interpolates them up to the device rate.
struct Upsampler {
    step: f64,
    phase: f64,
    prev: f32,
    cur: f32,
    block: [i16; BLOCK],
    next: usize,
}

impl Upsampler {
    fn new(device_rate: f64) -> Self {
        Upsampler { step: CORE_RATE / device_rate, phase: 0.0, prev: 0.0, cur: 0.0, block: [0; BLOCK], next: BLOCK }
    }

    fn pop(&mut self) -> f32 {
        if self.next == BLOCK {
            // SAFETY: `block` holds BLOCK samples; the core writes at most that many.
            unsafe { terralink_core::terralink_audio_read_playback(self.block.as_mut_ptr(), BLOCK) };
            self.next = 0;
        }
        let s = self.block[self.next];
        self.next += 1;
        s as f32 / 32768.0
    }

    fn sample(&mut self) -> f32 {
        while self.phase >= 1.0 {
            self.phase -= 1.0;
            self.prev = self.cur;
            self.cur = self.pop();
        }
        let s = self.prev + (self.cur - self.prev) * self.phase as f32;
        self.phase += self.step;
        s
    }
}

/// 425 Hz for 1 s, then 4 s of silence, repeating.
struct Ringback {
    rate: f64,
    n: u64,
}

impl Ringback {
    fn sample(&mut self) -> f32 {
        let t = self.n as f64 / self.rate;
        self.n += 1;
        if t % 5.0 < 1.0 {
            0.18 * (2.0 * std::f64::consts::PI * 425.0 * t).sin() as f32
        } else {
            0.0
        }
    }
}

fn build_output<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &StreamConfig,
    source: Source,
) -> Result<Stream, String> {
    let channels = config.channels as usize;
    let rate = config.sample_rate.0 as f64;
    let mut up = Upsampler::new(rate);
    let mut tone = Ringback { rate, n: 0 };
    let mut at = 0.0f64;
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _| {
                for frame in data.chunks_mut(channels) {
                    let s = match &source {
                        Source::Core => up.sample(),
                        Source::Ringback => tone.sample(),
                        Source::Alert(sound) => {
                            at = (at + sound.rate / rate) % sound.samples.len() as f64;
                            sound.at(at)
                        }
                    };
                    let v = T::from_sample(s);
                    frame.iter_mut().for_each(|c| *c = v);
                }
            },
            |e| eprintln!("TerraLink: speaker error: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
}

fn build_input<T: SizedSample>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut sink: impl FnMut(&[i16]) + Send + 'static,
) -> Result<Stream, String>
where
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let step = CORE_RATE / config.sample_rate.0 as f64;
    // Averages the device samples that fall in each 16 kHz slot (a simple low-pass), then hands
    // the sink a block at a time.
    let (mut phase, mut sum, mut count) = (0.0f64, 0.0f32, 0u32);
    let mut block = [0i16; BLOCK];
    let mut filled = 0usize;
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                for frame in data.chunks(channels) {
                    let mono = frame.iter().map(|&s| s.to_sample::<f32>()).sum::<f32>() / channels as f32;
                    sum += mono;
                    count += 1;
                    phase += step;
                    if phase >= 1.0 {
                        phase -= 1.0;
                        let s = (sum / count as f32).clamp(-1.0, 1.0);
                        block[filled] = (s * 32767.0) as i16;
                        filled += 1;
                        sum = 0.0;
                        count = 0;
                        if filled == BLOCK {
                            sink(&block);
                            filled = 0;
                        }
                    }
                }
            },
            |e| eprintln!("TerraLink: microphone error: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_alert_repeats_without_a_gap() {
        for kind in [terralink_core::AlertKind::Ring, terralink_core::AlertKind::Sos] {
            let l = Loop::from_wav(&terralink_core::alert_sound(kind), 0.5).unwrap();
            assert_eq!(l.rate, 22_050.0);
            assert!(l.samples.iter().all(|s| s.abs() <= 0.5) && l.samples.iter().any(|s| s.abs() > 0.2));
            let n = l.samples.len() as f64;
            // Past the end it goes on from the start.
            assert!((l.at(n - 0.5) - (l.samples[l.samples.len() - 1] + l.samples[0]) / 2.0).abs() < 1e-4);
            assert_eq!(l.at(n), l.samples[0]);
        }
        assert!(Loop::from_wav(&[0; 20], 1.0).is_none());
    }
}
