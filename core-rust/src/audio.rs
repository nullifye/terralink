//! Real-time voice pipeline.
//!
//! ```text
//!  mic callback ──write_capture──▶ [SPSC i16 ring] ──pop_capture_frame──▶ TX task (Opus encode, seal, UDP)
//!  UDP RX task ──push_packet──▶ [SPSC packet ring] ──▶ jitter buffer ──Opus decode/FEC/PLC──▶ read_playback ──▶ speaker
//! ```
//!
//! A call has up to `MAX_STREAMS` incoming streams, one per participant the device hears
//! directly: each has its own jitter buffer and decoder, and the speaker plays their sum. The
//! host of a group call also gets each decoded stream back (`pop_decoded`), to mix every
//! member's audio for the others.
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
/// Incoming streams in one call: the host of a group call hears up to 5 members.
pub const MAX_STREAMS: usize = 5;
const PACKET_RING: usize = 32 * MAX_STREAMS;
/// Decoded frames kept per stream for the host's mix (drops beyond 100 ms).
const DECODED_RING_FRAMES: usize = 5;

pub const JITTER_SLOTS: usize = 8;
const PREBUFFER_FRAMES: usize = 2; // 40 ms target delay
const MAX_DEPTH_FRAMES: u32 = 5; // 100 ms max (PRD jitter buffer capacity)
const MAX_CONSECUTIVE_MISSES: u32 = 5; // then go silent and re-prebuffer

#[derive(Clone, Copy)]
pub struct VoicePacket {
    /// Which incoming stream (call participant) it belongs to.
    pub stream: u8,
    pub seq: u32,
    pub len: u16,
    pub data: [u8; MAX_OPUS_BYTES],
}

impl VoicePacket {
    #[cfg(test)]
    pub fn new(seq: u32, payload: &[u8]) -> Option<Self> {
        Self::on_stream(0, seq, payload)
    }

    pub fn on_stream(stream: u8, seq: u32, payload: &[u8]) -> Option<Self> {
        if payload.is_empty() || payload.len() > MAX_OPUS_BYTES || stream as usize >= MAX_STREAMS {
            return None;
        }
        let mut data = [0u8; MAX_OPUS_BYTES];
        data[..payload.len()].copy_from_slice(payload);
        Some(Self {
            stream,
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

/// Lock-free call counters for the stats overlay. Loss is counted per incoming stream, from
/// each sender's own sequence numbers; the worst stream is reported.
#[derive(Default)]
pub struct CallCounters {
    pub tx_packets: AtomicU64,
    pub rx_packets: AtomicU64,
    pub rx_bytes: AtomicU64,
    pub fec_frames: AtomicU64,
    pub plc_frames: AtomicU64,
    pub buffer_frames: AtomicU32,
    streams: [StreamCounters; MAX_STREAMS],
}

#[derive(Default)]
struct StreamCounters {
    rx: AtomicU64,
    first_seq: AtomicU32,
    high_seq: AtomicU32,
    seq_init: AtomicBool,
}

impl StreamCounters {
    fn reset(&self) {
        self.rx.store(0, Ordering::Relaxed);
        self.seq_init.store(false, Ordering::Relaxed);
    }

    fn loss_pct(&self) -> f32 {
        if !self.seq_init.load(Ordering::Relaxed) {
            return 0.0;
        }
        let expected = self
            .high_seq
            .load(Ordering::Relaxed)
            .wrapping_sub(self.first_seq.load(Ordering::Relaxed)) as u64
            + 1;
        let rx = self.rx.load(Ordering::Relaxed).min(expected);
        (expected - rx) as f32 * 100.0 / expected as f32
    }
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
        for s in &self.streams {
            s.reset();
        }
    }

    /// Forgets a stream's loss history (its slot now carries another participant).
    pub fn reset_stream(&self, stream: usize) {
        if let Some(s) = self.streams.get(stream) {
            s.reset();
        }
    }

    pub fn on_rx(&self, seq: u32, payload_bytes: usize) {
        self.on_rx_stream(0, seq, payload_bytes);
    }

    pub fn on_rx_stream(&self, stream: usize, seq: u32, payload_bytes: usize) {
        let Some(s) = self.streams.get(stream) else { return };
        if !s.seq_init.swap(true, Ordering::Relaxed) {
            s.first_seq.store(seq, Ordering::Relaxed);
            s.high_seq.store(seq, Ordering::Relaxed);
        } else {
            let high = s.high_seq.load(Ordering::Relaxed);
            if seq.wrapping_sub(high) < 0x8000_0000 {
                s.high_seq.store(seq, Ordering::Relaxed);
            }
        }
        s.rx.fetch_add(1, Ordering::Relaxed);
        self.rx_packets.fetch_add(1, Ordering::Relaxed);
        self.rx_bytes.fetch_add(payload_bytes as u64, Ordering::Relaxed);
    }

    /// The worst stream's loss.
    pub fn loss_pct(&self) -> f32 {
        self.streams.iter().map(StreamCounters::loss_pct).fold(0.0, f32::max)
    }
}

/// One incoming stream: its reorder buffer, decoder and current frame.
struct StreamSlot {
    jitter: JitterBuffer,
    decoder: Option<Decoder>,
    frame: [i16; FRAME_SAMPLES],
}

struct Playout {
    pkt_cons: HeapCons<VoicePacket>,
    streams: Vec<StreamSlot>,
    /// Streams in use this call.
    count: usize,
    /// The sum of the streams for the speaker.
    frame: [i16; FRAME_SAMPLES],
    pos: usize,
    /// Decoded frames per stream for the host's mix.
    decoded_prod: Vec<HeapProd<i16>>,
}

pub struct AudioPipeline {
    active: AtomicBool,
    cap_prod: Mutex<HeapProd<i16>>,
    cap_cons: Mutex<HeapCons<i16>>,
    pkt_prod: Mutex<HeapProd<VoicePacket>>,
    playout: Mutex<Playout>,
    decoded_cons: Vec<Mutex<HeapCons<i16>>>,
    /// This device hosts a group call: keep decoded frames for `pop_decoded`.
    mix_minus: AtomicBool,
    pub stats: CallCounters,
}

impl Default for AudioPipeline {
    fn default() -> Self {
        Self::new()
    }
}

/// `a + b`, clipped to the i16 range.
pub fn mix_into(acc: &mut [i16; FRAME_SAMPLES], add: &[i16; FRAME_SAMPLES]) {
    for (a, b) in acc.iter_mut().zip(add) {
        *a = a.saturating_add(*b);
    }
}

impl AudioPipeline {
    pub fn new() -> Self {
        let (cap_prod, cap_cons) = HeapRb::<i16>::new(FRAME_SAMPLES * CAPTURE_RING_FRAMES).split();
        let (pkt_prod, pkt_cons) = HeapRb::<VoicePacket>::new(PACKET_RING).split();
        let (decoded_prod, decoded_cons): (Vec<_>, Vec<_>) = (0..MAX_STREAMS)
            .map(|_| {
                let (p, c) = HeapRb::<i16>::new(FRAME_SAMPLES * DECODED_RING_FRAMES).split();
                (p, Mutex::new(c))
            })
            .unzip();
        Self {
            active: AtomicBool::new(false),
            cap_prod: Mutex::new(cap_prod),
            cap_cons: Mutex::new(cap_cons),
            pkt_prod: Mutex::new(pkt_prod),
            playout: Mutex::new(Playout {
                pkt_cons,
                streams: (0..MAX_STREAMS)
                    .map(|_| StreamSlot { jitter: JitterBuffer::default(), decoder: None, frame: [0; FRAME_SAMPLES] })
                    .collect(),
                count: 0,
                frame: [0; FRAME_SAMPLES],
                pos: FRAME_SAMPLES,
                decoded_prod,
            }),
            decoded_cons,
            mix_minus: AtomicBool::new(false),
            stats: CallCounters::default(),
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    /// Prepares a fresh decoder & empty buffers for a 1:1 call (not real-time).
    pub fn activate(&self) -> bool {
        self.activate_streams(1, false)
    }

    /// Prepares `streams` decoders and empty buffers for a call (not real-time). `mix_minus`:
    /// this device hosts a group call and mixes the streams for each member.
    pub fn activate_streams(&self, streams: usize, mix_minus: bool) -> bool {
        let streams = streams.clamp(1, MAX_STREAMS);
        let mut decoders = Vec::with_capacity(streams);
        for _ in 0..streams {
            match Decoder::new(SampleRate::Hz16000, Channels::Mono) {
                Ok(d) => decoders.push(d),
                Err(_) => return false,
            }
        }
        if let Ok(mut p) = self.playout.lock() {
            let n = p.pkt_cons.occupied_len();
            p.pkt_cons.skip(n);
            for (slot, dec) in p.streams.iter_mut().zip(decoders.into_iter().map(Some).chain(std::iter::repeat_with(|| None))) {
                slot.jitter.reset();
                slot.decoder = dec;
            }
            p.count = streams;
            p.pos = FRAME_SAMPLES;
        }
        for c in &self.decoded_cons {
            if let Ok(mut c) = c.lock() {
                let n = c.occupied_len();
                c.skip(n);
            }
        }
        if let Ok(mut c) = self.cap_cons.lock() {
            let n = c.occupied_len();
            c.skip(n);
        }
        self.stats.reset();
        self.mix_minus.store(mix_minus, Ordering::Release);
        self.active.store(true, Ordering::Release);
        true
    }

    pub fn deactivate(&self) {
        self.active.store(false, Ordering::Release);
        self.mix_minus.store(false, Ordering::Release);
        if let Ok(mut p) = self.playout.lock() {
            for slot in p.streams.iter_mut() {
                slot.decoder = None;
                slot.jitter.reset();
            }
            p.count = 0;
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
        if p.count == 0 {
            out.fill(0);
            return;
        }
        let mix_minus = self.mix_minus.load(Ordering::Relaxed);
        let mut filled = 0;
        while filled < out.len() {
            if p.pos >= FRAME_SAMPLES {
                while let Some(pkt) = p.pkt_cons.try_pop() {
                    if let Some(slot) = p.streams.get_mut(pkt.stream as usize) {
                        slot.jitter.insert(pkt);
                    }
                }
                p.frame.fill(0);
                let mut depth = 0;
                for (i, slot) in p.streams.iter_mut().take(p.count).enumerate() {
                    let Some(dec) = slot.decoder.as_mut() else { continue };
                    match slot.jitter.next(dec, &mut slot.frame) {
                        FrameKind::Fec => {
                            self.stats.fec_frames.fetch_add(1, Ordering::Relaxed);
                        }
                        FrameKind::Plc => {
                            self.stats.plc_frames.fetch_add(1, Ordering::Relaxed);
                        }
                        _ => {}
                    }
                    depth = depth.max(slot.jitter.depth_frames());
                    mix_into(&mut p.frame, &slot.frame);
                    if mix_minus {
                        let prod = &mut p.decoded_prod[i];
                        if prod.vacant_len() >= FRAME_SAMPLES {
                            prod.push_slice(&slot.frame);
                        }
                    }
                }
                self.stats.buffer_frames.store(depth, Ordering::Relaxed);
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

    /// Host of a group call: the next decoded 20 ms frame of `stream`, if one is waiting.
    pub fn pop_decoded(&self, stream: usize, out: &mut [i16; FRAME_SAMPLES]) -> bool {
        let Some(c) = self.decoded_cons.get(stream) else { return false };
        let Ok(mut c) = c.lock() else { return false };
        if c.occupied_len() < FRAME_SAMPLES {
            return false;
        }
        c.pop_slice(out) == FRAME_SAMPLES
    }

    pub fn push_packet(&self, seq: u32, opus: &[u8]) {
        self.push_stream_packet(0, seq, opus);
    }

    /// A packet of incoming stream `stream` (the call participant in that slot).
    pub fn push_stream_packet(&self, stream: u8, seq: u32, opus: &[u8]) {
        if !self.is_active() {
            return;
        }
        if let Some(pkt) = VoicePacket::on_stream(stream, seq, opus) {
            if let Ok(mut prod) = self.pkt_prod.lock() {
                let _ = prod.try_push(pkt);
            }
            self.stats.on_rx_stream(stream as usize, seq, opus.len());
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
    fn mixing_clips_instead_of_wrapping() {
        let mut a = [30_000i16; FRAME_SAMPLES];
        mix_into(&mut a, &[10_000; FRAME_SAMPLES]);
        assert_eq!(a[0], i16::MAX);
        let mut b = [-30_000i16; FRAME_SAMPLES];
        mix_into(&mut b, &[-10_000; FRAME_SAMPLES]);
        assert_eq!(b[0], i16::MIN);
    }

    #[test]
    fn several_streams_are_mixed_and_kept_apart_for_the_host() {
        let pipe = AudioPipeline::new();
        assert!(pipe.activate_streams(2, true));
        let mut encs = [VoiceEncoder::new().unwrap(), VoiceEncoder::new().unwrap()];
        let mut opus = [0u8; MAX_OPUS_BYTES];
        let mut phase = 0f32;
        let (mut heard, mut kept) = (0f64, [0f64; 2]);
        for seq in 0..50u32 {
            let mut pcm = [0i16; FRAME_SAMPLES];
            for s in pcm.iter_mut() {
                *s = (phase.sin() * 8_000.0) as i16;
                phase += 2.0 * std::f32::consts::PI * 440.0 / SAMPLE_RATE as f32;
            }
            // Stream 0 talks; stream 1 sends silence.
            let silent = [0i16; FRAME_SAMPLES];
            for (i, frame) in [&pcm, &silent].into_iter().enumerate() {
                let n = encs[i].encode(frame, &mut opus).unwrap();
                pipe.push_stream_packet(i as u8, seq, &opus[..n]);
            }
            let mut out = [0i16; FRAME_SAMPLES];
            pipe.read_playback(&mut out);
            heard += out.iter().map(|s| (*s as f64).powi(2)).sum::<f64>();
            for (i, k) in kept.iter_mut().enumerate() {
                let mut f = [0i16; FRAME_SAMPLES];
                while pipe.pop_decoded(i, &mut f) {
                    *k += f.iter().map(|s| (*s as f64).powi(2)).sum::<f64>();
                }
            }
        }
        assert!(heard > 0.0, "the speaker plays the mix");
        assert!(kept[0] > 1000.0 * kept[1].max(1.0), "each stream is kept on its own: {kept:?}");
        assert!(pipe.stats.loss_pct() < 0.01);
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
