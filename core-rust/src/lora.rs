//! TerraLink frames over a Meshtastic LoRa radio.
//!
//! The platform connects to the radio over Bluetooth and passes its client-API messages through;
//! this module speaks that API (see `meshtastic`), splits TerraLink frames into LoRa-sized
//! fragments, and paces them out by priority. Every TerraLink node heard on a radio's LoRa mesh is
//! a "LoRa neighbour"; the firmware does the physical LoRa relaying.
//!
//! Fragment layout (inside `Data.payload`, port PRIVATE_APP):
//! `[0x54 'T'][0x4C 'L'][version 1][flags][message id u16 BE][index][count]` + up to 192 bytes.
//! flags bit 0: body is deflated; bits 4..7: kind (0 = frame, 1 = hello request).

use crate::{
    meshtastic::{self, FromRadio, OutPacket, PRIVATE_APP},
    transport::MAX_FRAME_BYTES,
    RadioDelegate,
};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub use crate::meshtastic::BROADCAST;

const MAGIC: [u8; 2] = [0x54, 0x4C];
const VERSION: u8 = 1;
const HEADER: usize = 8;
/// Fragment body size: header + body stay well under the 233-byte Data payload limit.
const CHUNK: usize = 192;
pub const MAX_FRAGMENTS: usize = 16;
/// Largest frame that fits LoRa after compression.
#[cfg(test)]
const MAX_LORA_FRAME: usize = CHUNK * MAX_FRAGMENTS;
const FLAG_DEFLATE: u8 = 0x01;
const KIND_FRAME: u8 = 0;
const KIND_HELLO_REQUEST: u8 = 1;
const REASSEMBLY_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_PARTIALS: usize = 32;
/// Fragments waiting to go out per radio.
const QUEUE_LIMIT: usize = 48;
/// Hops the Meshtastic firmware relays each packet (its default; at most 7).
pub const HOP_LIMIT: u32 = 3;
/// Until the radio reports its queue, assume this much room.
const ASSUMED_FREE: u32 = 2;
/// With no queue report for this long, send one more packet anyway.
const QUEUE_REPORT_STALE: Duration = Duration::from_secs(5);
const MIN_WRITE_GAP: Duration = Duration::from_millis(250);

/// Send priority on the air: user traffic first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    /// Hellos and announces.
    Low = 0,
    /// Emergency broadcasts.
    Mid = 1,
    /// Chat, receipts, handshakes and session resets.
    High = 2,
}

/// What the node should do after radio input.
#[derive(Debug)]
pub enum RadioEvent {
    /// Configuration finished: the radio can carry traffic. Say hello.
    Ready,
    /// A complete TerraLink frame (MessagePack `Wire`, without the length prefix) from `node`,
    /// with the signal of its last fragment (dBm; 0 when the radio didn't say).
    Frame { node: u32, wire: Vec<u8>, rssi: i32 },
    /// `node` doesn't know us yet and asks for our hello.
    HelloRequest { node: u32 },
    /// The radio restarted: configuration starts again, and LoRa neighbours are stale.
    Rebooted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub radio_id: u32,
    pub name: String,
    pub node_num: u32,
    pub ready: bool,
    pub queued: u16,
}

// ---------------------------------------------------------------------------
// Fragments
// ---------------------------------------------------------------------------

/// Splits a frame into fragments. None when it can't fit in MAX_FRAGMENTS.
pub fn fragment(msg_id: u16, kind: u8, body: &[u8]) -> Option<Vec<Vec<u8>>> {
    let (flags, data) = {
        let packed = miniz_oxide::deflate::compress_to_vec(body, 6);
        if packed.len() < body.len() {
            (FLAG_DEFLATE, packed)
        } else {
            (0, body.to_vec())
        }
    };
    let count = data.len().div_ceil(CHUNK).max(1);
    if count > MAX_FRAGMENTS {
        return None;
    }
    let id = msg_id.to_be_bytes();
    Some(
        (0..count)
            .map(|i| {
                let chunk = &data[(i * CHUNK).min(data.len())..((i + 1) * CHUNK).min(data.len())];
                let mut f = Vec::with_capacity(HEADER + chunk.len());
                f.extend_from_slice(&MAGIC);
                f.extend_from_slice(&[VERSION, flags | (kind << 4), id[0], id[1], i as u8, count as u8]);
                f.extend_from_slice(chunk);
                f
            })
            .collect(),
    )
}

/// Whether a frame fits LoRa (MAX_FRAGMENTS after compression).
pub fn fits(body: &[u8]) -> bool {
    fragment(0, KIND_FRAME, body).is_some()
}

struct Partial {
    flags: u8,
    parts: Vec<Option<Vec<u8>>>,
    first: Instant,
}

/// Rebuilds frames from fragments, per sender.
#[derive(Default)]
pub struct Reassembler {
    partial: HashMap<(u32, u16), Partial>,
}

/// A reassembled message: (kind, body).
type Message = (u8, Vec<u8>);

impl Reassembler {
    /// Feeds one fragment. Returns the message once all fragments arrived.
    pub fn push(&mut self, from: u32, frag: &[u8], now: Instant) -> Option<Message> {
        if frag.len() < HEADER || frag[..2] != MAGIC || frag[2] != VERSION {
            return None;
        }
        let (flags, id, index, count) = (frag[3], u16::from_be_bytes([frag[4], frag[5]]), frag[6] as usize, frag[7] as usize);
        if count == 0 || count > MAX_FRAGMENTS || index >= count {
            return None;
        }
        let body = &frag[HEADER..];
        let parts = if count == 1 {
            vec![body.to_vec()]
        } else {
            self.partial.retain(|_, p| now.saturating_duration_since(p.first) < REASSEMBLY_TIMEOUT);
            if self.partial.len() >= MAX_PARTIALS && !self.partial.contains_key(&(from, id)) {
                return None;
            }
            let p = self.partial.entry((from, id)).or_insert_with(|| Partial { flags, parts: vec![None; count], first: now });
            if p.parts.len() != count || p.flags != flags {
                // A reused message id with a different shape: start over.
                *p = Partial { flags, parts: vec![None; count], first: now };
            }
            p.parts[index] = Some(body.to_vec());
            if p.parts.iter().any(Option::is_none) {
                return None;
            }
            self.partial.remove(&(from, id))?.parts.into_iter().flatten().collect()
        };
        let data: Vec<u8> = parts.concat();
        let body = if flags & FLAG_DEFLATE != 0 {
            miniz_oxide::inflate::decompress_to_vec_with_limit(&data, MAX_FRAME_BYTES).ok()?
        } else {
            data
        };
        Some((flags >> 4, body))
    }
}

// ---------------------------------------------------------------------------
// Radios
// ---------------------------------------------------------------------------

struct Outgoing {
    prio: Priority,
    to: u32,
    payload: Vec<u8>,
}

struct Radio {
    name: String,
    config_id: u32,
    node_num: u32,
    ready: bool,
    free: u32,
    free_at: Instant,
    last_write: Option<Instant>,
    queue: VecDeque<Outgoing>,
    reasm: Reassembler,
    next_msg: u16,
}

/// Every attached radio. Writes go out through the platform's `RadioDelegate`.
#[derive(Default)]
pub struct Radios {
    radios: Mutex<HashMap<u32, Radio>>,
    delegate: Mutex<Option<Arc<dyn RadioDelegate>>>,
}

fn random_u32() -> u32 {
    u32::from_be_bytes(crate::crypto::random_bytes::<4>()).max(1)
}

impl Radios {
    pub fn set_delegate(&self, d: Arc<dyn RadioDelegate>) {
        if let Ok(mut g) = self.delegate.lock() {
            *g = Some(d);
        }
    }

    fn delegate(&self) -> Option<Arc<dyn RadioDelegate>> {
        self.delegate.lock().ok().and_then(|d| d.clone())
    }

    pub fn is_empty(&self) -> bool {
        self.radios.lock().map(|r| r.is_empty()).unwrap_or(true)
    }

    fn write(&self, id: u32, bytes: Vec<u8>) -> bool {
        self.delegate().is_some_and(|d| d.write_to_radio(id, bytes))
    }

    /// The platform connected to a radio: start the configuration download.
    pub fn attach(&self, id: u32, name: &str) {
        let config_id = random_u32();
        {
            let Ok(mut r) = self.radios.lock() else { return };
            r.insert(
                id,
                Radio {
                    name: crate::mesh::clean_meta(name),
                    config_id,
                    node_num: 0,
                    ready: false,
                    free: ASSUMED_FREE,
                    free_at: Instant::now(),
                    last_write: None,
                    queue: VecDeque::new(),
                    reasm: Reassembler::default(),
                    next_msg: random_u32() as u16,
                },
            );
        }
        self.write(id, meshtastic::want_config(config_id));
    }

    pub fn detach(&self, id: u32) -> bool {
        self.radios.lock().map(|mut r| r.remove(&id).is_some()).unwrap_or(false)
    }

    pub fn ids(&self) -> Vec<u32> {
        self.radios.lock().map(|r| r.keys().copied().collect()).unwrap_or_default()
    }

    pub fn is_ready(&self, id: u32) -> bool {
        self.radios.lock().ok().and_then(|r| r.get(&id).map(|x| x.ready)).unwrap_or(false)
    }

    pub fn status(&self) -> Vec<Status> {
        let mut v: Vec<Status> = self
            .radios
            .lock()
            .map(|r| {
                r.iter()
                    .map(|(id, x)| Status {
                        radio_id: *id,
                        name: x.name.clone(),
                        node_num: x.node_num,
                        ready: x.ready,
                        queued: x.queue.len().min(u16::MAX as usize) as u16,
                    })
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by_key(|s| s.radio_id);
        v
    }

    /// One FromRadio message from the platform.
    pub fn input(&self, id: u32, bytes: &[u8], now: Instant) -> Vec<RadioEvent> {
        let f: FromRadio = meshtastic::decode_from_radio(bytes);
        let mut events = Vec::new();
        let mut restart = None;
        {
            let Ok(mut radios) = self.radios.lock() else { return events };
            let Some(r) = radios.get_mut(&id) else { return events };
            if let Some(n) = f.my_node_num {
                r.node_num = n;
            }
            if let Some(free) = f.queue_free {
                r.free = free;
                r.free_at = now;
            }
            if f.config_complete_id == Some(r.config_id) && !r.ready {
                r.ready = true;
                events.push(RadioEvent::Ready);
            }
            if f.rebooted {
                r.ready = false;
                r.config_id = random_u32();
                r.queue.clear();
                restart = Some(r.config_id);
                events.push(RadioEvent::Rebooted);
            }
            if let Some(p) = f.packet {
                // Our own packets echo back on some firmware.
                if p.portnum == PRIVATE_APP && p.from != r.node_num {
                    if let Some((kind, body)) = r.reasm.push(p.from, &p.payload, now) {
                        match kind {
                            KIND_FRAME => events.push(RadioEvent::Frame { node: p.from, wire: body, rssi: p.rx_rssi }),
                            KIND_HELLO_REQUEST => events.push(RadioEvent::HelloRequest { node: p.from }),
                            _ => {}
                        }
                    }
                }
            }
        }
        if let Some(cid) = restart {
            self.write(id, meshtastic::want_config(cid));
        }
        events
    }

    /// Queues a frame (MessagePack `Wire`, without the length prefix) for `to` (BROADCAST for all).
    /// False when the radio isn't ready, the frame is too big, or the queue is full of more
    /// important traffic.
    pub fn send(&self, id: u32, to: u32, wire: &[u8], prio: Priority) -> bool {
        self.enqueue(id, to, KIND_FRAME, wire, prio)
    }

    pub fn request_hello(&self, id: u32, to: u32) -> bool {
        self.enqueue(id, to, KIND_HELLO_REQUEST, &[], Priority::Low)
    }

    fn enqueue(&self, id: u32, to: u32, kind: u8, body: &[u8], prio: Priority) -> bool {
        let Ok(mut radios) = self.radios.lock() else { return false };
        let Some(r) = radios.get_mut(&id) else { return false };
        if !r.ready {
            return false;
        }
        let msg = r.next_msg;
        r.next_msg = r.next_msg.wrapping_add(1);
        let Some(frags) = fragment(msg, kind, body) else { return false };
        // Make room by dropping queued fragments of lower priority, newest first.
        while r.queue.len() + frags.len() > QUEUE_LIMIT {
            match r.queue.iter().rposition(|o| o.prio < prio) {
                Some(i) => {
                    r.queue.remove(i);
                }
                None => return false,
            }
        }
        // Behind everything of equal or higher priority, ahead of lower.
        let at = r.queue.iter().position(|o| o.prio < prio).unwrap_or(r.queue.len());
        for (i, payload) in frags.into_iter().enumerate() {
            r.queue.insert(at + i, Outgoing { prio, to, payload });
        }
        true
    }

    /// Writes queued fragments while the radio has room. Returns true when more are waiting.
    pub fn pump(&self, now: Instant) -> bool {
        let mut writes: Vec<(u32, Vec<u8>)> = Vec::new();
        let mut waiting = false;
        if let Ok(mut radios) = self.radios.lock() {
            for (id, r) in radios.iter_mut() {
                if !r.ready || r.queue.is_empty() {
                    continue;
                }
                if r.free == 0 && now.saturating_duration_since(r.free_at) >= QUEUE_REPORT_STALE {
                    r.free = 1;
                    r.free_at = now;
                }
                let gap_ok = r.last_write.is_none_or(|t| now.saturating_duration_since(t) >= MIN_WRITE_GAP);
                if r.free > 0 && gap_ok {
                    if let Some(o) = r.queue.pop_front() {
                        let p = OutPacket {
                            to: o.to,
                            id: random_u32(),
                            hop_limit: HOP_LIMIT,
                            want_ack: o.to != BROADCAST,
                            payload: o.payload,
                        };
                        writes.push((*id, meshtastic::to_radio_packet(&p)));
                        r.free -= 1;
                        r.last_write = Some(now);
                    }
                }
                waiting |= !r.queue.is_empty();
            }
        }
        for (id, bytes) in writes {
            // The platform's write queue is full: the fragment is lost, the outbox retries.
            self.write(id, bytes);
        }
        waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meshtastic::encode_from_radio as radio;

    #[derive(Default)]
    struct Capture(Mutex<Vec<(u32, Vec<u8>)>>);
    impl RadioDelegate for Capture {
        fn write_to_radio(&self, radio_id: u32, data: Vec<u8>) -> bool {
            self.0.lock().unwrap().push((radio_id, data));
            true
        }
    }

    /// Incompressible bytes (xorshift).
    fn noise(n: usize) -> Vec<u8> {
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    fn ready_radio() -> (Radios, Arc<Capture>) {
        let radios = Radios::default();
        let cap = Arc::new(Capture::default());
        radios.set_delegate(cap.clone());
        radios.attach(1, "T-Beam");
        let (want, _) = radio::decode_to_radio(&cap.0.lock().unwrap()[0].1);
        let now = Instant::now();
        radios.input(1, &radio::my_info(0x10), now);
        let ev = radios.input(1, &radio::config_complete(want.unwrap()), now);
        assert!(matches!(ev.as_slice(), [RadioEvent::Ready]));
        cap.0.lock().unwrap().clear();
        (radios, cap)
    }

    #[test]
    fn fragments_round_trip_with_and_without_compression() {
        let now = Instant::now();
        let text: Vec<u8> = b"hello mesh ".repeat(200); // compresses well
        let noise: Vec<u8> = noise(1000);
        for body in [text, noise, Vec::new()] {
            let frags = fragment(7, KIND_FRAME, &body).unwrap();
            assert!(frags.iter().all(|f| f.len() <= HEADER + CHUNK));
            let mut r = Reassembler::default();
            let mut out = None;
            // Out of order.
            for f in frags.iter().rev() {
                out = r.push(42, f, now).or(out);
            }
            assert_eq!(out, Some((KIND_FRAME, body)));
        }
    }

    #[test]
    fn reassembly_rejects_bad_input_and_expires() {
        let now = Instant::now();
        let mut r = Reassembler::default();
        assert!(r.push(1, b"XX\x01\x00\x00\x01\x00\x01abc", now).is_none(), "bad magic");
        assert!(r.push(1, b"TL\x01\x00\x00\x01\x05\x02abc", now).is_none(), "index past count");
        assert!(r.push(1, b"TL\x01\x00\x00\x01\x00\x11abc", now).is_none(), "too many fragments");
        let big: Vec<u8> = noise(800);
        let frags = fragment(9, KIND_FRAME, &big).unwrap();
        assert!(frags.len() > 2);
        assert!(r.push(1, &frags[0], now).is_none());
        // The rest arrive too late: the first is gone, so nothing completes.
        let late = now + REASSEMBLY_TIMEOUT + Duration::from_secs(1);
        for f in &frags[1..] {
            assert!(r.push(1, f, late).is_none());
        }
        // Same id from another sender doesn't mix in.
        assert!(r.push(2, &frags[0], late).is_none());
        // Too big for LoRa at all.
        assert!(fragment(1, KIND_FRAME, &[]).is_some(), "empty frames fit");
        let huge: Vec<u8> = noise(MAX_LORA_FRAME * 2);
        assert!(fragment(1, KIND_FRAME, &huge).is_none());
    }

    #[test]
    fn config_handshake_and_frames_from_the_mesh() {
        let (radios, _) = ready_radio();
        assert!(radios.is_ready(1));
        assert_eq!(radios.status()[0].node_num, 0x10);
        let frags = fragment(3, KIND_FRAME, b"wire bytes").unwrap();
        let ev = radios.input(1, &radio::packet(0x20, BROADCAST, &frags[0]), Instant::now());
        match ev.as_slice() {
            [RadioEvent::Frame { node: 0x20, wire, .. }] => assert_eq!(wire, b"wire bytes"),
            other => panic!("{other:?}"),
        }
        // Our own echo is ignored.
        assert!(radios.input(1, &radio::packet(0x10, BROADCAST, &frags[0]), Instant::now()).is_empty());
        // A reboot starts the configuration again.
        assert!(matches!(radios.input(1, &[0x40, 0x01], Instant::now()).as_slice(), [RadioEvent::Rebooted]));
        assert!(!radios.is_ready(1));
    }

    #[test]
    fn queue_paces_by_free_slots_and_priority() {
        let (radios, cap) = ready_radio();
        let mut now = Instant::now();
        radios.input(1, &radio::queue_status(1), now);
        assert!(radios.send(1, BROADCAST, b"announce", Priority::Low));
        assert!(radios.send(1, 0x30, b"chat", Priority::High));
        assert!(radios.pump(now), "one slot: one write, one waiting");
        let sent = cap.0.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        let (_, p) = radio::decode_to_radio(&sent[0].1);
        let p = p.unwrap();
        assert_eq!((p.to, p.want_ack, p.hop_limit), (0x30, true, HOP_LIMIT), "chat jumps the queue");
        // No room and no report: nothing more until the report goes stale.
        now += Duration::from_secs(1);
        assert!(radios.pump(now));
        assert_eq!(cap.0.lock().unwrap().len(), 1);
        now += QUEUE_REPORT_STALE;
        assert!(!radios.pump(now));
        let (_, p) = radio::decode_to_radio(&cap.0.lock().unwrap()[1].1);
        assert_eq!((p.as_ref().unwrap().to, p.unwrap().want_ack), (BROADCAST, false));
    }

    #[test]
    fn full_queue_drops_lower_priority_first() {
        let (radios, _) = ready_radio();
        let blob: Vec<u8> = noise(CHUNK * 8);
        let mut accepted = 0;
        while radios.send(1, BROADCAST, &blob, Priority::Low) {
            accepted += 1;
        }
        assert_eq!(accepted, QUEUE_LIMIT / 8);
        // Chat still gets in, pushing announces out.
        assert!(radios.send(1, 0x30, &blob, Priority::High));
        assert_eq!(radios.status()[0].queued as usize, QUEUE_LIMIT);
        assert!(!radios.send(1, BROADCAST, &blob, Priority::Low));
    }
}
