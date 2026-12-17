//! A connection through two GATT characteristics, for devices whose apps can't open L2CAP
//! channels: Windows. One side writes to `GATT_WRITE`, the other indicates on `GATT_INDICATE`.
//! Messages are cut into packets the way google/nearby does it (internal/weave). Each packet
//! starts with one byte: its kind, a number from 0 to 7, and whether it begins or ends a message.

use crate::{
    wire::{Closer, Link, LinkRead, MAX_FRAME},
    Error, Result,
};
use std::{
    io::{self, Read, Write},
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

/// The connecting device writes here.
pub const GATT_WRITE: &str = "00000100-0004-1000-8000-001a11000101";
/// The other one answers here.
pub const GATT_INDICATE: &str = "00000100-0004-1000-8000-001a11000102";
/// Holds the full announcement, to be read by devices that only saw the short one.
pub const GATT_ADVERT: &str = "00000000-0000-3000-8000-000000000000";

const CONTROL: u8 = 0x80;
const REQUEST: u8 = CONTROL;
const CONFIRM: u8 = CONTROL | 1;
const KIND: u8 = 0x8F;
const FIRST: u8 = 8;
const LAST: u8 = 4;
/// The only version there is.
const VERSION: [u8; 2] = [0, 1];
/// What fits in a characteristic.
const MAX_PACKET: usize = 512;
const MIN_PACKET: usize = 20;
/// Asks the other side for the smallest packets. Android's Bluetooth can miss what MTU was agreed
/// if that happens right after connecting, and then sends nothing larger.
pub const GATT_SMALL: usize = MIN_PACKET;
const SETUP: Duration = Duration::from_secs(10);

/// Sends one packet and waits until the other side has it. False if the connection is gone.
pub type SendPacket = Box<dyn FnMut(&[u8]) -> bool + Send>;

/// The two characteristics, as the app has connected them.
pub struct Gatt {
    pub send: SendPacket,
    /// Packets from the other side. Ends when the connection does.
    pub packets: Receiver<Vec<u8>>,
    /// The largest packet, which is the connection's MTU less 3.
    pub max_packet: usize,
    /// The largest packet to ask the other side for when connecting. If it is less than
    /// `max_packet`, only the other side's packets are limited.
    pub max_reply: usize,
    /// Disconnects, from any thread, and ends `packets`.
    pub close: Closer,
}

impl Link {
    /// Agrees on the packet size. `connecting`: this device opened the connection.
    pub fn gatt(gatt: Gatt, connecting: bool) -> Result<Self> {
        let Gatt { send, packets, max_packet, max_reply, close } = gatt;
        let mut writer = PacketWriter { send, next: 0, max: max_packet.clamp(MIN_PACKET, MAX_PACKET), buf: Vec::new() };
        let mut reader = PacketReader { packets, next: 0, ready: Vec::new(), at: 0, timeout: SETUP };
        let result = if connecting { request(&mut writer, &mut reader, max_reply) } else { confirm(&mut writer, &mut reader) };
        if let Err(e) = result {
            close();
            return Err(e);
        }
        Ok(Self { read: Box::new(reader), write: Box::new(writer), close, bluetooth: None, gatt: true })
    }
}

fn size(b: &[u8]) -> Option<usize> {
    let b: [u8; 2] = b.try_into().ok()?;
    Some(usize::from(u16::from_be_bytes(b)))
}

fn request(w: &mut PacketWriter, r: &mut PacketReader, max_reply: usize) -> Result<()> {
    let ask = max_reply.clamp(MIN_PACKET, w.max);
    let max = u16::try_from(ask).map_err(|_| Error::Internal)?.to_be_bytes();
    w.packet(REQUEST, &[VERSION, VERSION, max].concat())?;
    let p = r.packet(Instant::now() + SETUP)?;
    match p.split_first() {
        Some((k, rest)) if k & KIND == CONFIRM && rest.starts_with(&VERSION) => {
            let chosen = rest.get(2..4).and_then(size).filter(|n| (MIN_PACKET..=ask).contains(n));
            let chosen = chosen.ok_or(Error::Protocol("bad packet size"))?;
            if ask == w.max {
                w.max = chosen;
            }
            Ok(())
        }
        _ => Err(Error::Unreachable),
    }
}

fn confirm(w: &mut PacketWriter, r: &mut PacketReader) -> Result<()> {
    let p = r.packet(Instant::now() + SETUP)?;
    let (kind, rest) = p.split_first().ok_or(Error::Protocol("empty packet"))?;
    let (oldest, newest) = (rest.get(..2).and_then(size), rest.get(2..4).and_then(size));
    if kind & KIND != REQUEST || oldest.is_none_or(|v| v > 1) || newest.is_none_or(|v| v < 1) {
        return Err(Error::Protocol("expected a connection request"));
    }
    // 0: whatever suits us.
    match rest.get(4..6).and_then(size) {
        Some(0) => {}
        Some(n) if n >= MIN_PACKET => w.max = w.max.min(n),
        _ => return Err(Error::Protocol("bad packet size")),
    }
    let max = u16::try_from(w.max).map_err(|_| Error::Internal)?.to_be_bytes();
    w.packet(CONFIRM, &[VERSION, max].concat())?;
    Ok(())
}

/// Takes what `ble` writes: the length of a message, then the message. Only the message travels.
struct PacketWriter {
    send: SendPacket,
    next: u8,
    max: usize,
    buf: Vec<u8>,
}

impl PacketWriter {
    fn packet(&mut self, head: u8, body: &[u8]) -> io::Result<()> {
        let mut p = Vec::with_capacity(1 + body.len());
        p.push(head | self.next << 4);
        p.extend_from_slice(body);
        self.next = (self.next + 1) & 7;
        if (self.send)(&p) { Ok(()) } else { Err(io::ErrorKind::BrokenPipe.into()) }
    }
}

impl Write for PacketWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let buf = std::mem::take(&mut self.buf);
        let Some((_, message)) = buf.split_first_chunk::<4>() else { return Ok(()) };
        let count = message.len().div_ceil(self.max - 1);
        for (i, part) in message.chunks(self.max - 1).enumerate() {
            let first = if i == 0 { FIRST } else { 0 };
            let last = if i + 1 == count { LAST } else { 0 };
            self.packet(first | last, part)?;
        }
        Ok(())
    }
}

struct PacketReader {
    packets: Receiver<Vec<u8>>,
    next: u8,
    /// A whole message after its length, and how much of it has been read.
    ready: Vec<u8>,
    at: usize,
    timeout: Duration,
}

impl PacketReader {
    fn packet(&mut self, deadline: Instant) -> Result<Vec<u8>> {
        let left = deadline.saturating_duration_since(Instant::now());
        let p = self.packets.recv_timeout(left).map_err(|e| match e {
            RecvTimeoutError::Timeout => Error::TimedOut,
            RecvTimeoutError::Disconnected => Error::Lost,
        })?;
        let head = *p.first().ok_or(Error::Protocol("empty packet"))?;
        if head >> 4 & 7 != self.next {
            return Err(Error::Protocol("a Bluetooth packet is missing"));
        }
        self.next = (self.next + 1) & 7;
        Ok(p)
    }

    fn message(&mut self) -> Result<()> {
        let deadline = Instant::now() + self.timeout;
        // Room for the length.
        let mut m = vec![0u8; 4];
        loop {
            let p = self.packet(deadline)?;
            let (head, body) = p.split_first().ok_or(Error::Protocol("empty packet"))?;
            if head & CONTROL != 0 {
                return Err(Error::Lost);
            }
            if (head & FIRST != 0) != (m.len() == 4) || body.is_empty() || m.len() + body.len() > MAX_FRAME + 11 {
                return Err(Error::Protocol("bad Bluetooth message"));
            }
            m.extend_from_slice(body);
            if head & LAST != 0 {
                break;
            }
        }
        let len = u32::try_from(m.len() - 4).map_err(|_| Error::Internal)?;
        m.splice(..4, len.to_be_bytes());
        (self.ready, self.at) = (m, 0);
        Ok(())
    }
}

impl Read for PacketReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.ready.len() {
            self.message().map_err(io::Error::other)?;
        }
        let n = self.ready.get(self.at..).unwrap_or_default().read(buf)?;
        self.at += n;
        Ok(n)
    }
}

impl LinkRead for PacketReader {
    fn set_timeout(&mut self, t: Duration) -> io::Result<()> {
        self.timeout = t;
        Ok(())
    }
}
