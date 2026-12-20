//! A Bluetooth link through two GATT characteristics, for PCs: Windows gives apps no L2CAP
//! channels. The phone or Mac connects and writes to one characteristic, the PC answers on the
//! other. Each write or answer is a packet:
//!
//! * `0x80`, version, largest packet the sender can take (BE ×2): opens a link, from the device
//!   that connected.
//! * `0x81`: closes it. The connection below may stay, as other apps can share it.
//! * 0–127, bytes: part of the stream that the core's frames make. The number goes up by one with
//!   every packet, so a lost one ends the link instead of garbling it.

use std::sync::Mutex;

const OPEN: u8 = 0x80;
const CLOSE: u8 = 0x81;
const VERSION: u8 = 1;
const NUMBERS: u8 = 0x80;
/// What fits with the smallest MTU, and what a characteristic holds.
const MIN_PACKET: usize = 20;
const MAX_PACKET: usize = 512;

const SERVICE: &str = "44600000-7465-7272-616c-696e6b000000";
const WRITE: &str = "44600001-7465-7272-616c-696e6b000000";
const ANSWER: &str = "44600002-7465-7272-616c-696e6b000000";

/// The service with the two characteristics. A PC never announces it: devices find the PC by its
/// beacon. The beacon's own service has the same two, for PCs where this one doesn't work.
pub fn link_service_uuid() -> String {
    SERVICE.into()
}

/// The characteristic to write to.
pub fn link_write_uuid() -> String {
    WRITE.into()
}

/// The characteristic the PC answers on.
pub fn link_answer_uuid() -> String {
    ANSWER.into()
}

/// What a packet from the other side says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkPacket {
    /// A new link. Packets to the other side may hold `max_packet` bytes.
    Open { max_packet: u32 },
    Data { bytes: Vec<u8> },
    Close,
    /// One went missing, or it isn't ours: close the link.
    Broken,
}

/// The packets of one link, both ways. A new link needs a new one.
#[derive(Default)]
pub struct LinkPackets {
    /// The numbers of the next packet out and in.
    out: Mutex<u8>,
    next: Mutex<u8>,
}

impl LinkPackets {
    pub fn new() -> Self {
        Self::default()
    }

    /// The first packet of the device that connected. `max_packet`: the largest it can take.
    pub fn opening(&self, max_packet: u32) -> Vec<u8> {
        let max = (max_packet as usize).clamp(MIN_PACKET, MAX_PACKET) as u16;
        let [hi, lo] = max.to_be_bytes();
        vec![OPEN, VERSION, hi, lo]
    }

    pub fn closing(&self) -> Vec<u8> {
        vec![CLOSE]
    }

    /// `data` as packets of at most `max_packet` bytes, to send in this order.
    pub fn cut(&self, data: Vec<u8>, max_packet: u32) -> Vec<Vec<u8>> {
        let room = (max_packet as usize).clamp(MIN_PACKET, MAX_PACKET) - 1;
        let Ok(mut n) = self.out.lock() else { return Vec::new() };
        data.chunks(room)
            .map(|part| {
                let mut p = Vec::with_capacity(part.len() + 1);
                p.push(*n);
                p.extend_from_slice(part);
                *n = (*n + 1) % NUMBERS;
                p
            })
            .collect()
    }

    pub fn read(&self, packet: Vec<u8>) -> LinkPacket {
        match packet.as_slice() {
            [OPEN, version, hi, lo, ..] if *version >= VERSION => {
                let max = usize::from(u16::from_be_bytes([*hi, *lo])).clamp(MIN_PACKET, MAX_PACKET);
                LinkPacket::Open { max_packet: max as u32 }
            }
            [CLOSE, ..] => LinkPacket::Close,
            [n, bytes @ ..] if *n < NUMBERS => {
                let Ok(mut next) = self.next.lock() else { return LinkPacket::Broken };
                if *n != *next {
                    return LinkPacket::Broken;
                }
                *next = (*next + 1) % NUMBERS;
                LinkPacket::Data { bytes: bytes.to_vec() }
            }
            _ => LinkPacket::Broken,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_make_the_same_stream_at_every_size() {
        for max in [20u32, 21, 100, 182, 244, 511, 512] {
            let (a, b) = (LinkPackets::new(), LinkPackets::new());
            let (mut sent, mut got) = (Vec::new(), Vec::new());
            // Long enough for the numbers to start over.
            for size in [1usize, 19, 20, 300, 511, 512, 5000, 70] {
                let data: Vec<u8> = (0..size).map(|i| (i * 7 + size) as u8).collect();
                sent.extend_from_slice(&data);
                for p in a.cut(data, max) {
                    assert!(p.len() > 1 && p.len() <= max as usize);
                    let LinkPacket::Data { bytes } = b.read(p) else { panic!("at {max}") };
                    got.extend(bytes);
                }
            }
            assert_eq!(sent, got, "at {max}");
        }
    }

    #[test]
    fn a_lost_or_repeated_packet_ends_the_link() {
        let (a, b) = (LinkPackets::new(), LinkPackets::new());
        let p = a.cut(vec![1; 100], 20);
        assert!(matches!(b.read(p[0].clone()), LinkPacket::Data { .. }));
        assert_eq!(b.read(p[2].clone()), LinkPacket::Broken);
        assert_eq!(b.read(p[0].clone()), LinkPacket::Broken);
        assert_eq!(b.read(Vec::new()), LinkPacket::Broken);
    }

    #[test]
    fn opening_and_closing() {
        let (a, b) = (LinkPackets::new(), LinkPackets::new());
        assert_eq!(b.read(a.opening(244)), LinkPacket::Open { max_packet: 244 });
        assert_eq!(b.read(a.opening(5)), LinkPacket::Open { max_packet: 20 });
        assert_eq!(b.read(a.opening(9000)), LinkPacket::Open { max_packet: 512 });
        assert_eq!(b.read(vec![0x80, 1]), LinkPacket::Broken);
        assert_eq!(b.read(vec![0x80, 0, 1, 0]), LinkPacket::Broken);
        assert_eq!(b.read(a.closing()), LinkPacket::Close);
        // The first data packet is number 0, whatever came before it.
        assert_eq!(b.read(a.cut(vec![5], 244).remove(0)), LinkPacket::Data { bytes: vec![5] });
    }
}
