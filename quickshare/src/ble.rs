//! Quick Share over Bluetooth Low Energy: what devices announce, and the connection through an
//! L2CAP channel. Formats from google/nearby (connections/implementation/mediums/ble), checked
//! against a real phone. The apps scan, announce and open the channel; the bytes are handled here.

use crate::{
    endpoint::{random, EndpointInfo, SERVICE_ID},
    error::{Error, Result},
    network::Network,
    proto::{control, SocketAck, SocketControl, SocketIntroduction},
    wire::{read_full, Link, LinkRead, MAX_FRAME},
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use prost::Message;
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read, Write},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// The Bluetooth service whose data carries the announcement.
pub const BLE_SERVICE: &str = "0000fef3-0000-1000-8000-00805f9b34fb";

/// Version 2, sockets version 2. The second bit marks the short form.
const ADVERT: u8 = 0b0100_1000;
const FAST: u8 = 0b10;
const HAS_PSM: u8 = 1;
/// Version 2, one slot.
const HEADER: u8 = 0b0100_0001;
/// Version 1, one device to one device.
const INNER: u8 = 0x23;
/// A Bloom filter of "NearbySharing", to be recognised by devices that look for it.
const FILTER: [u8; 10] = [0x20, 0, 0, 0x10, 0x02, 0, 0, 0x03, 0, 0];
const MAX_ADVERT: usize = 512;

const SETUP: Duration = Duration::from_secs(10);

// ---- announcements ----

/// What a Bluetooth announcement says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Seen {
    /// Too little room for the name: `fetch` it through this channel. `version` changes with it.
    /// `psm` is 0 if the device has no L2CAP channel.
    Ask { psm: u16, version: u32 },
    Device { endpoint_id: String, info: EndpointInfo, psm: Option<u16> },
}

/// Reads the service data of a Bluetooth announcement, or what `fetch` returned.
pub(crate) fn parse(data: &[u8]) -> Option<Seen> {
    header(data).or_else(|| advertisement(data))
}

fn header(data: &[u8]) -> Option<Seen> {
    // As text, or as it is.
    let b: [u8; 17] = data.try_into().ok().or_else(|| URL_SAFE_NO_PAD.decode(data).ok()?.try_into().ok())?;
    let [head, rest @ ..] = b;
    let (filter, rest) = rest.split_first_chunk::<10>()?;
    let (hash, psm) = rest.split_first_chunk::<4>()?;
    let psm = u16::from_be_bytes(psm.try_into().ok()?);
    let ours = filter.iter().zip(FILTER).all(|(a, b)| a & b == b);
    (head >> 5 == 2 && head & 0xF != 0 && ours)
        .then(|| Seen::Ask { psm, version: u32::from_be_bytes(*hash) })
}

fn advertisement(data: &[u8]) -> Option<Seen> {
    let (&head, rest) = data.split_first()?;
    if head >> 5 != 2 {
        return None;
    }
    let fast = head & FAST != 0;
    let (inner, rest) = if fast {
        let (&len, rest) = rest.split_first()?;
        rest.split_at_checked(usize::from(len))?
    } else {
        let rest = rest.strip_prefix(&SERVICE_ID)?;
        let (len, rest) = rest.split_first_chunk::<4>()?;
        rest.split_at_checked(usize::try_from(u32::from_be_bytes(*len)).ok()?)?
    };
    let (&pcp, inner) = inner.split_first()?;
    let inner = if fast { inner } else { inner.strip_prefix(&SERVICE_ID)? };
    let (id, inner) = inner.split_first_chunk::<4>()?;
    let (&len, inner) = inner.split_first()?;
    let info = EndpointInfo::parse(inner.get(..usize::from(len))?)?;
    if pcp != INNER || !id.iter().all(u8::is_ascii_alphanumeric) {
        return None;
    }
    // Two random bytes, then what was added later.
    let psm = match rest {
        [_, _, extra, a, b, ..] if extra & HAS_PSM != 0 => Some(u16::from_be_bytes([*a, *b])).filter(|p| *p != 0),
        _ => None,
    };
    Some(Seen::Device { endpoint_id: id.iter().map(|b| char::from(*b)).collect(), info, psm })
}

/// What this device announces while it receives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BleAdvert {
    /// Service data for an ordinary announcement: only just fits.
    pub header: Vec<u8>,
    /// The same 6 bytes shorter, which older devices may not read.
    pub short_header: Vec<u8>,
    /// Service data for an extended one, and what those who ask through the channel get.
    pub full: Vec<u8>,
}

impl BleAdvert {
    /// `psm` is 0 without an L2CAP channel.
    pub(crate) fn new(endpoint_id: &[u8; 4], endpoint_info: &[u8], psm: u16) -> Result<Self> {
        let mut inner = vec![INNER];
        inner.extend_from_slice(&SERVICE_ID);
        inner.extend_from_slice(endpoint_id);
        inner.push(u8::try_from(endpoint_info.len()).map_err(|_| Error::Internal)?);
        inner.extend_from_slice(endpoint_info);
        // The address for classic Bluetooth, which apps can't know, and two empty fields.
        inner.extend_from_slice(&[0; 8]);

        let mut full = vec![ADVERT];
        full.extend_from_slice(&SERVICE_ID);
        full.extend_from_slice(&u32::try_from(inner.len()).map_err(|_| Error::Internal)?.to_be_bytes());
        full.extend_from_slice(&inner);
        full.extend_from_slice(&random::<2>()?);
        if psm != 0 {
            full.push(HAS_PSM);
            full.extend_from_slice(&psm.to_be_bytes());
        }

        let mut header = vec![HEADER];
        header.extend_from_slice(&FILTER);
        header.extend_from_slice(&advert_version(&full).to_be_bytes());
        header.extend_from_slice(&psm.to_be_bytes());
        Ok(Self { header: URL_SAFE_NO_PAD.encode(&header).into_bytes(), short_header: header, full })
    }
}

/// The `version` in the short form of the announcement whose full form this is. A phone can offer
/// several Quick Share services, one for each app: this tells which one was heard.
pub fn advert_version(full: &[u8]) -> u32 {
    u32::from_be_bytes(Sha256::digest(full).first_chunk().copied().unwrap_or_default())
}

// ---- the channel ----

mod command {
    pub const REQUEST_ADVERT: u8 = 1;
    pub const ADVERT_FINISHED: u8 = 2;
    pub const REQUEST_CONNECTION: u8 = 3;
    pub const ADVERT: u8 = 21;
    pub const NOT_FOUND: u8 = 22;
    pub const CONNECTION_READY: u8 = 23;
}

type Writer = Arc<Mutex<Box<dyn Write + Send>>>;

/// Everything in the channel is a packet after its length: a command, a control message (after
/// three zeros), or data (after the service's id).
fn write_packet(w: &Writer, parts: &[&[u8]]) -> io::Result<()> {
    let body = parts.concat();
    let len = u32::try_from(body.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut w = w.lock().unwrap_or_else(PoisonError::into_inner);
    w.write_all(&[&len.to_be_bytes(), body.as_slice()].concat())?;
    w.flush()
}

fn read_packet(r: &mut dyn LinkRead, max: usize, deadline: Instant) -> Result<Vec<u8>> {
    let mut len = [0u8; 4];
    read_full(r, &mut len, deadline)?;
    let len = usize::try_from(u32::from_be_bytes(len)).unwrap_or(usize::MAX);
    if len == 0 || len > max {
        return Err(Error::Protocol("bad Bluetooth packet"));
    }
    let mut b = vec![0u8; len];
    read_full(r, &mut b, deadline)?;
    Ok(b)
}

fn write_control(w: &Writer, m: &SocketControl) -> io::Result<()> {
    write_packet(w, &[&[0; 3], &m.encode_to_vec()])
}

/// Asks a device for its full announcement. Uses up the channel.
pub(crate) fn fetch(link: Link) -> Result<Seen> {
    let Link { mut read, write, close, .. } = link;
    let result = (|| {
        let deadline = Instant::now() + SETUP;
        let write: Writer = Arc::new(Mutex::new(write));
        write_packet(&write, &[&[command::REQUEST_ADVERT, 0, 3], &SERVICE_ID])?;
        let reply = read_packet(&mut *read, MAX_ADVERT, deadline)?;
        let _ = write_packet(&write, &[&[command::ADVERT_FINISHED]]);
        match reply.as_slice() {
            [command::ADVERT, _, _, data @ ..] => advertisement(data).ok_or(Error::Protocol("unreadable announcement")),
            _ => Err(Error::Unreachable),
        }
    })();
    close();
    result
}

/// Starts a connection through a channel that this device opened.
pub(crate) fn connect(link: Link, network: Arc<dyn Network>) -> Result<Link> {
    let (deadline, gatt) = (Instant::now() + SETUP, link.gatt);
    wrap(link, network, |read, write| {
        if !gatt {
            write_packet(write, &[&[command::REQUEST_CONNECTION]])?;
            match read_packet(read, MAX_ADVERT, deadline)?.as_slice() {
                [command::CONNECTION_READY, ..] => {}
                _ => return Err(Error::Unreachable),
            }
        }
        write_control(
            write,
            &SocketControl {
                kind: Some(control::INTRODUCTION),
                introduction: Some(SocketIntroduction { service: Some(SERVICE_ID.to_vec()), version: Some(2) }),
                ack: None,
            },
        )?;
        Ok(())
    })
}

/// Serves a channel that another device opened, until it wants to connect.
pub(crate) fn serve(link: Link, network: Arc<dyn Network>, full: &[u8]) -> Result<Link> {
    if link.gatt {
        return wrap(link, network, |_, _| Ok(()));
    }
    let deadline = Instant::now() + SETUP;
    wrap(link, network, |read, write| loop {
        match read_packet(read, MAX_ADVERT, deadline)?.as_slice() {
            [command::REQUEST_ADVERT, _, _, service @ ..] if service == SERVICE_ID => {
                let len = u16::try_from(full.len()).map_err(|_| Error::Internal)?;
                write_packet(write, &[&[command::ADVERT], &len.to_be_bytes(), full])?;
            }
            [command::REQUEST_ADVERT, ..] => write_packet(write, &[&[command::NOT_FOUND]])?,
            [command::REQUEST_CONNECTION, ..] => {
                write_packet(write, &[&[command::CONNECTION_READY]])?;
                return Ok(());
            }
            _ => {}
        }
    })
}

/// Runs `setup` on the raw channel, then turns it into a stream of frames like any other.
fn wrap(
    link: Link,
    network: Arc<dyn Network>,
    setup: impl FnOnce(&mut dyn LinkRead, &Writer) -> Result<()>,
) -> Result<Link> {
    let Link { mut read, write, close, gatt, .. } = link;
    let write: Writer = Arc::new(Mutex::new(write));
    setup(&mut *read, &write).inspect_err(|_| close())?;
    let reader = PacketReader { read, write: write.clone(), packet: Vec::new(), at: 0, timeout: SETUP };
    let writer = PacketWriter { write, frame: Vec::new() };
    Ok(Link { read: Box::new(reader), write: Box::new(writer), close, bluetooth: Some(network), gatt })
}

struct PacketReader {
    read: Box<dyn LinkRead>,
    write: Writer,
    packet: Vec<u8>,
    at: usize,
    timeout: Duration,
}

impl PacketReader {
    /// The next packet with data, which is never empty. Confirms it, as phones expect.
    fn fill(&mut self) -> Result<()> {
        let deadline = Instant::now() + self.timeout;
        loop {
            let p = read_packet(&mut *self.read, MAX_FRAME + 7, deadline)?;
            if p.len() > SERVICE_ID.len() && p.starts_with(&SERVICE_ID) {
                let ack = SocketAck { service: Some(SERVICE_ID.to_vec()), size: i32::try_from(p.len()).ok() };
                // The other side may have hung up already, once it has sent everything. What it
                // sent still counts.
                let _ = write_control(
                    &self.write,
                    &SocketControl { kind: Some(control::ACK), introduction: None, ack: Some(ack) },
                );
                (self.packet, self.at) = (p, SERVICE_ID.len());
                return Ok(());
            }
            // Confirmations, and a goodbye that the end of the channel repeats.
            if !p.starts_with(&[0; 3]) {
                return Err(Error::Protocol("unknown Bluetooth packet"));
            }
        }
    }
}

impl Read for PacketReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.packet.len() {
            self.fill().map_err(io::Error::other)?;
        }
        let n = self.packet.get(self.at..).unwrap_or_default().read(buf)?;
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

/// One packet for each frame: they end with a flush.
struct PacketWriter {
    write: Writer,
    frame: Vec<u8>,
}

impl Write for PacketWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.frame.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let frame = std::mem::take(&mut self.frame);
        if frame.is_empty() {
            return Ok(());
        }
        write_packet(&self.write, &[&SERVICE_ID, &frame])
    }
}
