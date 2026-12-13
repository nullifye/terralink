//! Real-time voice pipeline.
//!
//! ```text
//!  mic callback ──write_capture──▶ [SPSC i16 ring] ──pop_capture_frame──▶ TX task (Opus encode, seal, UDP)
//!  UDP RX task ──push_packet──▶ [SPSC packet ring] ──▶ jitter buffer ──Opus decode/FEC/PLC──▶ read_playback ──▶ speaker
//! ```
//!
//! All buffers are allocated once. The audio-thread entry points (`write_capture`,
//! `read_playback`) only use `try_lock` (never blocking) and never allocate; Opus
//! decoding happens at playout time so forward error correction and packet-loss
//! concealment can fill gaps.

use audiopus::{
    coder::{Decoder, Encoder},
    packet::Packet,
    Application, Bitrate, Channels, MutSignals, SampleRate,
};
use ringbuf::{
    traits::{Consumer, Observer, Producer, Split},
    HeapCons, HeapProd, HeapRb,
};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    Mutex,
};

pub const SAMPLE_RATE: u32 = 16_000;
pub const FRAME_SAMPLES: usize = 320; // 20 ms @ 16 kHz
pub const MAX_OPUS_BYTES: usize = 160;
pub const OPUS_BITRATE: i32 = 20_000; // within the PRD's 16–24 kbps window
/// Calls over a Bluetooth link: about 35 kbps on air each way with framing and encryption.
pub const BLE_BITRATE: i32 = 16_000;
/// Calls over a slow Bluetooth link (Long Range), sent two packets per frame.
pub const BLE_SLOW_BITRATE: i32 = 10_000;
const CAPTURE_RING_FRAMES: usize = 10;
const MAX_CAPTURE_BACKLOG_FRAMES: usize = 5; // drop old mic audio beyond 100 ms
const PACKET_RING: usize = 32;

pub const JITTER_SLOTS: usize = 8;
const PREBUFFER_FRAMES: usize = 2; // 40 ms target delay
const MAX_DEPTH_FRAMES: u32 = 5; // 100 ms max (PRD jitter buffer capacity)
const MAX_CONSECUTIVE_MISSES: u32 = 5; // then go silent and re-prebuffer

#[derive(Clone, Copy)]
pub struct VoicePacket {
    pub seq: u32,
    pub len: u16,
    pub data: [u8; MAX_OPUS_BYTES],
}

impl VoicePacket {
    pub fn new(seq: u32, payload: &[u8]) -> Option<Self> {
        if payload.is_empty() || payload.len() > MAX_OPUS_BYTES {
            return None;
        }
        let mut data = [0u8; MAX_OPUS_BYTES];
        data[..payload.len()].copy_from_slice(payload);
        Some(Self {
            seq,
            len: payload.len() as u16,
            data,
        })
    }

    pub fn payload(&self) -> &[u8] {
        &self.data[..self.len as usize]
    }
}

pub trait FrameDecoder {
    /// Decodes exactly `out.len()` samples. `packet = None` → packet-loss concealment.
    fn decode_frame(&mut self, packet: Option<&[u8]>, fec: bool, out: &mut [i16]) -> bool;
}

impl FrameDecoder for Decoder {
    fn decode_frame(&mut self, packet: Option<&[u8]>, fec: bool, out: &mut [i16]) -> bool {
        let want = out.len();
        let Ok(signals) = MutSignals::try_from(out) else { return false };
        let r = match packet {
            Some(p) => match Packet::try_from(p) {
                Ok(pkt) => self.decode(Some(pkt), signals, fec),
                Err(_) => return false,
            },
            None => self.decode(None, signals, false),
        };
        matches!(r, Ok(n) if n == want)
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum FrameKind {
    Normal,
    Fec,
    Plc,
    Silence,
}

/// Fixed-size reorder buffer indexed by sequence number.
pub struct JitterBuffer {
    slots: [Option<VoicePacket>; JITTER_SLOTS],
    next_seq: u32,
    started: bool,
    misses: u32,
}

impl Default for JitterBuffer {
    fn default() -> Self {
        Self {
            slots: [None; JITTER_SLOTS],
            next_seq: 0,
            started: false,
            misses: 0,
        }
    }
}

impl JitterBuffer {
    pub fn reset(&mut self) {
        self.slots = [None; JITTER_SLOTS];
        self.started = false;
        self.misses = 0;
    }

    fn slot(seq: u32) -> usize {
        seq as usize % JITTER_SLOTS
    }

    fn buffered(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    pub fn depth_frames(&self) -> u32 {
        self.slots
            .iter()
            .flatten()
            .map(|p| p.seq.wrapping_sub(self.next_seq).wrapping_add(1))
            .filter(|d| *d < 0x8000_0000)
            .max()
            .unwrap_or(0)
    }

    pub fn insert(&mut self, p: VoicePacket) {
        if self.started {
            let ahead = p.seq.wrapping_sub(self.next_seq);
            if ahead >= 0x8000_0000 {
                return; // late: already played or concealed
            }
            if ahead as usize >= JITTER_SLOTS {
                self.reset(); // big jump (e.g. after a PTT pause): resynchronise
            }
        }
        self.slots[Self::slot(p.seq)] = Some(p);
    }

    fn take_if(&mut self, seq: u32) -> Option<VoicePacket> {
        let i = Self::slot(seq);
        match self.slots[i] {
            Some(p) if p.seq == seq => self.slots[i].take(),
            _ => None,
        }
    }

    fn peek(&self, seq: u32) -> Option<&VoicePacket> {
        self.slots[Self::slot(seq)].as_ref().filter(|p| p.seq == seq)
    }

    pub fn next<D: FrameDecoder>(&mut self, dec: &mut D, out: &mut [i16; FRAME_SAMPLES]) -> FrameKind {
        if !self.started {
            if self.buffered() < PREBUFFER_FRAMES {
                out.fill(0);
                return FrameKind::Silence;
            }
            let base = self.slots.iter().flatten().map(|p| p.seq).next().unwrap_or(0);
            // earliest sequence number (wrap-aware relative to an arbitrary member)
            self.next_seq = self
                .slots
                .iter()
                .flatten()
                .map(|p| p.seq)
                .min_by_key(|s| s.wrapping_sub(base).wrapping_add(0x4000_0000))
                .unwrap_or(base);
            self.started = true;
            self.misses = 0;
        }

        // Bound latency to the 100 ms window: skip the oldest frames if too deep.
        while self.depth_frames() > MAX_DEPTH_FRAMES {
            self.take_if(self.next_seq);
            self.next_seq = self.next_seq.wrapping_add(1);
        }

        let seq = self.next_seq;
        let kind = if let Some(p) = self.take_if(seq) {
            self.misses = 0;
            if dec.decode_frame(Some(p.payload()), false, out) {
                FrameKind::Normal
            } else {
                out.fill(0);
                FrameKind::Plc
            }
        } else if let Some(next) = self.peek(seq.wrapping_add(1)).copied() {
            // Recover the missing frame from the in-band FEC copy in the next packet.
            self.misses = 0;
            if dec.decode_frame(Some(next.payload()), true, out) {
                FrameKind::Fec
            } else {
                out.fill(0);
                FrameKind::Plc
            }
        } else {
            self.misses += 1;
            if self.misses > MAX_CONSECUTIVE_MISSES {
                self.reset();
                out.fill(0);
                return FrameKind::Silence;
            }
            if !dec.decode_frame(None, false, out) {
                out.fill(0);
            }
            FrameKind::Plc
        };
        self.next_seq = seq.wrapping_add(1);
        kind
    }
}

/// Lock-free call counters for the stats overlay.
#[derive(Default)]
pub struct CallCounters {
    pub tx_packets: AtomicU64,
    pub rx_packets: AtomicU64,
    pub rx_bytes: AtomicU64,
    pub fec_frames: AtomicU64,
    pub plc_frames: AtomicU64,
    pub buffer_frames: AtomicU32,
    first_seq: AtomicU32,
    high_seq: AtomicU32,
    seq_init: AtomicBool,
}

impl CallCounters {
    pub fn reset(&self) {
        for c in [
            &self.tx_packets,
            &self.rx_packets,
            &self.rx_bytes,
            &self.fec_frames,
            &self.plc_frames,
        ] {
            c.store(0, Ordering::Relaxed);
        }
        self.buffer_frames.store(0, Ordering::Relaxed);
        self.seq_init.store(false, Ordering::Relaxed);
    }

    pub fn on_rx(&self, seq: u32, payload_bytes: usize) {
        if !self.seq_init.swap(true, Ordering::Relaxed) {
            self.first_seq.store(seq, Ordering::Relaxed);
            self.high_seq.store(seq, Ordering::Relaxed);
        } else {
            let high = self.high_seq.load(Ordering::Relaxed);
            if seq.wrapping_sub(high) < 0x8000_0000 {
                self.high_seq.store(seq, Ordering::Relaxed);
            }
        }
        self.rx_packets.fetch_add(1, Ordering::Relaxed);
        self.rx_bytes.fetch_add(payload_bytes as u64, Ordering::Relaxed);
    }

    pub fn loss_pct(&self) -> f32 {
        if !self.seq_init.load(Ordering::Relaxed) {
            return 0.0;
        }
        let expected = self
            .high_seq
            .load(Ordering::Relaxed)
            .wrapping_sub(self.first_seq.load(Ordering::Relaxed)) as u64
            + 1;
        let rx = self.rx_packets.load(Ordering::Relaxed).min(expected);
        (expected - rx) as f32 * 100.0 / expected as f32
    }
}

struct Playout {
    pkt_cons: HeapCons<VoicePacket>,
    jitter: JitterBuffer,
    decoder: Option<Decoder>,
    frame: [i16; FRAME_SAMPLES],
    pos: usize,
}

pub struct AudioPipeline {
    active: AtomicBool,
    cap_prod: Mutex<HeapProd<i16>>,
    cap_cons: Mutex<HeapCons<i16>>,
    pkt_prod: Mutex<HeapProd<VoicePacket>>,
    playout: Mutex<Playout>,
    pub stats: CallCounters,
}

impl Default for AudioPipeline {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioPipeline {
    pub fn new() -> Self {
        let (cap_prod, cap_cons) = HeapRb::<i16>::new(FRAME_SAMPLES * CAPTURE_RING_FRAMES).split();
        let (pkt_prod, pkt_cons) = HeapRb::<VoicePacket>::new(PACKET_RING).split();
        Self {
            active: AtomicBool::new(false),
            cap_prod: Mutex::new(cap_prod),
            cap_cons: Mutex::new(cap_cons),
            pkt_prod: Mutex::new(pkt_prod),
            playout: Mutex::new(Playout {
                pkt_cons,
                jitter: JitterBuffer::default(),
                decoder: None,
                frame: [0; FRAME_SAMPLES],
                pos: FRAME_SAMPLES,
            }),
            stats: CallCounters::default(),
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    /// Prepares a fresh decoder & empty buffers for a new call (not real-time).
    pub fn activate(&self) -> bool {
        let decoder = match Decoder::new(SampleRate::Hz16000, Channels::Mono) {
            Ok(d) => d,
            Err(_) => return false,
        };
        if let Ok(mut p) = self.playout.lock() {
            let n = p.pkt_cons.occupied_len();
            p.pkt_cons.skip(n);
            p.jitter.reset();
            p.decoder = Some(decoder);
            p.pos = FRAME_SAMPLES;
        }
        if let Ok(mut c) = self.cap_cons.lock() {
            let n = c.occupied_len();
            c.skip(n);
        }
        self.stats.reset();
        self.active.store(true, Ordering::Release);
        true
    }

    pub fn deactivate(&self) {
        self.active.store(false, Ordering::Release);
        if let Ok(mut p) = self.playout.lock() {
            p.decoder = None;
            p.jitter.reset();
        }
    }

    // ---- audio thread ------------------------------------------------------

    pub fn write_capture(&self, samples: &[i16]) {
        if !self.is_active() {
            return;
        }
        if let Ok(mut prod) = self.cap_prod.try_lock() {
            prod.push_slice(samples);
        }
    }

    pub fn read_playback(&self, out: &mut [i16]) {
        if !self.is_active() {
            out.fill(0);
            return;
        }
        let Ok(mut guard) = self.playout.try_lock() else {
            out.fill(0);
            return;
        };
        let p = &mut *guard;
        let Some(dec) = p.decoder.as_mut() else {
            out.fill(0);
            return;
        };
        let mut filled = 0;
        while filled < out.len() {
            if p.pos >= FRAME_SAMPLES {
                while let Some(pkt) = p.pkt_cons.try_pop() {
                    p.jitter.insert(pkt);
                }
                match p.jitter.next(dec, &mut p.frame) {
                    FrameKind::Fec => {
                        self.stats.fec_frames.fetch_add(1, Ordering::Relaxed);
                    }
                    FrameKind::Plc => {
                        self.stats.plc_frames.fetch_add(1, Ordering::Relaxed);
                    }
                    _ => {}
                }
                self.stats
                    .buffer_frames
                    .store(p.jitter.depth_frames(), Ordering::Relaxed);
                p.pos = 0;
            }
            let n = (FRAME_SAMPLES - p.pos).min(out.len() - filled);
            out[filled..filled + n].copy_from_slice(&p.frame[p.pos..p.pos + n]);
            p.pos += n;
            filled += n;
        }
    }

    // ---- network side ------------------------------------------------------

    /// Pops one 20 ms capture frame if available, dropping stale backlog.
    pub fn pop_capture_frame(&self, out: &mut [i16; FRAME_SAMPLES]) -> bool {
        let Ok(mut c) = self.cap_cons.lock() else { return false };
        while c.occupied_len() > FRAME_SAMPLES * MAX_CAPTURE_BACKLOG_FRAMES {
            c.skip(FRAME_SAMPLES);
        }
        if c.occupied_len() < FRAME_SAMPLES {
            return false;
        }
        c.pop_slice(out) == FRAME_SAMPLES
    }

    pub fn push_packet(&self, seq: u32, opus: &[u8]) {
        if !self.is_active() {
            return;
        }
        if let Some(pkt) = VoicePacket::new(seq, opus) {
            if let Ok(mut prod) = self.pkt_prod.lock() {
                let _ = prod.try_push(pkt);
            }
            self.stats.on_rx(seq, opus.len());
        }
    }
}

pub struct VoiceEncoder(Encoder);

impl VoiceEncoder {
    pub fn new() -> Option<Self> {
        let mut e = Encoder::new(SampleRate::Hz16000, Channels::Mono, Application::Voip).ok()?;
        e.set_bitrate(Bitrate::BitsPerSecond(OPUS_BITRATE)).ok()?;
        e.set_inband_fec(true).ok()?;
        e.set_packet_loss_perc(10).ok()?;
        Some(Self(e))
    }

    /// Changes the bitrate for the next frames. False when Opus refused it.
    pub fn set_bitrate(&mut self, bits_per_sec: i32) -> bool {
        self.0.set_bitrate(Bitrate::BitsPerSecond(bits_per_sec)).is_ok()
    }

    pub fn encode(&mut self, pcm: &[i16; FRAME_SAMPLES], out: &mut [u8]) -> Option<usize> {
        self.0.encode(pcm, out).ok().filter(|n| *n > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decoder mock: Normal frames carry the packet's first byte, FEC frames 100+byte.
    struct Mock;
    impl FrameDecoder for Mock {
        fn decode_frame(&mut self, packet: Option<&[u8]>, fec: bool, out: &mut [i16]) -> bool {
            let v = match packet {
                Some(p) if fec => 100 + p[0] as i16,
                Some(p) => p[0] as i16,
                None => -1,
            };
            out.fill(v);
            true
        }
    }

    fn pkt(seq: u32) -> VoicePacket {
        VoicePacket::new(seq, &[seq as u8]).unwrap()
    }

    fn play(jb: &mut JitterBuffer) -> (FrameKind, i16) {
        let mut out = [0i16; FRAME_SAMPLES];
        let k = jb.next(&mut Mock, &mut out);
        (k, out[0])
    }

    #[test]
    fn prebuffers_then_reorders() {
        let mut jb = JitterBuffer::default();
        jb.insert(pkt(11));
        assert_eq!(play(&mut jb).0, FrameKind::Silence);
        jb.insert(pkt(10)); // arrives out of order
        assert_eq!(play(&mut jb), (FrameKind::Normal, 10));
        assert_eq!(play(&mut jb), (FrameKind::Normal, 11));
    }

    #[test]
    fn fec_then_plc_then_silence() {
        let mut jb = JitterBuffer::default();
        for s in [0, 1, 3] {
            jb.insert(pkt(s));
        }
        assert_eq!(play(&mut jb), (FrameKind::Normal, 0));
        assert_eq!(play(&mut jb), (FrameKind::Normal, 1));
        assert_eq!(play(&mut jb), (FrameKind::Fec, 103)); // seq 2 lost, recovered from 3
        assert_eq!(play(&mut jb), (FrameKind::Normal, 3));
        for _ in 0..MAX_CONSECUTIVE_MISSES {
            assert_eq!(play(&mut jb).0, FrameKind::Plc);
        }
        assert_eq!(play(&mut jb).0, FrameKind::Silence);
        // late packet after reset does not break anything; new talk spurt resyncs
        jb.insert(pkt(500));
        jb.insert(pkt(501));
        assert_eq!(play(&mut jb), (FrameKind::Normal, 500u32 as u8 as i16));
    }

    #[test]
    fn latency_is_bounded() {
        let mut jb = JitterBuffer::default();
        for s in 0..8 {
            jb.insert(pkt(s));
        }
        play(&mut jb);
        assert!(jb.depth_frames() <= MAX_DEPTH_FRAMES);
    }

    #[test]
    fn opus_roundtrip_through_pipeline() {
        let pipe = AudioPipeline::new();
        assert!(pipe.activate());
        let mut enc = VoiceEncoder::new().unwrap();
        let mut phase = 0f32;
        let mut opus = [0u8; MAX_OPUS_BYTES];
        let mut energy = 0f64;
        let mut total_bytes = 0usize;
        for seq in 0..50u32 {
            let mut pcm = [0i16; FRAME_SAMPLES];
            for s in pcm.iter_mut() {
                *s = (phase.sin() * 10_000.0) as i16;
                phase += 2.0 * std::f32::consts::PI * 440.0 / SAMPLE_RATE as f32;
            }
            pipe.write_capture(&pcm);
            let mut frame = [0i16; FRAME_SAMPLES];
            assert!(pipe.pop_capture_frame(&mut frame));
            let n = enc.encode(&frame, &mut opus).unwrap();
            total_bytes += n;
            pipe.push_packet(seq, &opus[..n]);
            // odd-sized platform buffer
            let mut out = [0i16; 256];
            pipe.read_playback(&mut out);
            energy += out.iter().map(|s| (*s as f64).powi(2)).sum::<f64>();
        }
        assert!(energy > 0.0);
        let avg = total_bytes / 50;
        assert!((20..=80).contains(&avg), "average opus frame {avg} bytes");
        assert!(pipe.stats.loss_pct() < 0.01);
    }
}
