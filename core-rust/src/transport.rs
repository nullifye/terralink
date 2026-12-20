//! Length-prefixed MessagePack framing over pooled, persistent links: TCP, which the core runs
//! itself, Bluetooth (BLE L2CAP) channels, which the platform runs and feeds bytes through
//! a `LinkDelegate`, and LoRa radios (see `lora`), which carry frames without the length prefix.

use crate::{
    lora::{self, Priority},
    mesh::Wire,
    LinkDelegate,
};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    runtime::Handle,
    sync::mpsc::{self, error::TrySendError},
    time::timeout,
};

pub const MAX_FRAME_BYTES: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const LINK_IDLE: Duration = Duration::from_secs(60);
const LINK_QUEUE: usize = 256;
/// Most Bluetooth links open at once (phones manage about 7 BLE connections in total).
pub const MAX_BLE_LINKS: usize = 6;
/// Inbound chunks queued per Bluetooth link before the link is dropped as overloaded.
const BLE_INBOUND_QUEUE: usize = 256;

pub type Frame = Arc<Vec<u8>>;

/// Where a frame for a direct neighbour goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LinkTarget {
    /// The neighbour's TCP listen address.
    Tcp(SocketAddr),
    /// A platform Bluetooth link, by the id the platform gave it.
    Ble(u32),
    /// A TerraLink node on a LoRa radio's mesh, by its Meshtastic node number.
    Lora { radio: u32, node: u32 },
    /// Every TerraLink node on a LoRa radio's mesh (one broadcast on the air).
    LoraCast(u32),
}

impl LinkTarget {
    /// The LoRa radio this target goes out on.
    pub fn radio(&self) -> Option<u32> {
        match self {
            LinkTarget::Lora { radio, .. } | LinkTarget::LoraCast(radio) => Some(*radio),
            _ => None,
        }
    }
}

/// Pulls one complete frame off the front of `buf`. `Ok(None)`: more bytes needed;
/// `Err`: a bad length or undecodable frame, so the stream can't be trusted any more.
pub fn take_frame(buf: &mut Vec<u8>) -> Result<Option<Wire>, ()> {
    if buf.len() < 4 {
        return Ok(None);
    }
    let len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(());
    }
    if buf.len() < 4 + len {
        return Ok(None);
    }
    let wire = rmp_serde::from_slice(&buf[4..4 + len]).map_err(|_| ())?;
    buf.drain(..4 + len);
    Ok(Some(wire))
}

pub fn encode_wire(w: &Wire) -> Option<Frame> {
    let body = rmp_serde::to_vec(w).ok()?;
    if body.len() > MAX_FRAME_BYTES {
        return None;
    }
    let mut v = Vec::with_capacity(4 + body.len());
    v.extend_from_slice(&(body.len() as u32).to_be_bytes());
    v.extend_from_slice(&body);
    Some(Arc::new(v))
}

pub async fn read_wire<R: AsyncRead + Unpin>(r: &mut R) -> Option<Wire> {
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf).await.ok()?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return None;
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload).await.ok()?;
    rmp_serde::from_slice(&payload).ok()
}

/// One outbound writer task per remote listen address. Sending never blocks the
/// caller: frames are queued and written by the link task; if the queue is full the
/// frame is dropped (reliable traffic is retried end-to-end by the outbox).
///
/// Bluetooth links are full duplex and owned by the platform: frames go out through the
/// delegate (which only enqueues), and inbound bytes are queued to one reader task per link.
pub struct LinkManager {
    rt: Handle,
    /// Hello frame sent first on every new link; swapped when the display name changes.
    hello: arc_swap::ArcSwap<Vec<u8>>,
    links: Mutex<HashMap<SocketAddr, mpsc::Sender<Frame>>>,
    delegate: Mutex<Option<Arc<dyn LinkDelegate>>>,
    ble: Mutex<HashMap<u32, BleLink>>,
    pub radios: lora::Radios,
    /// Told how connections to neighbours fare (see `LinkEvent`).
    events: Arc<std::sync::OnceLock<LinkEventSink>>,
    pub traffic: TrafficCounters,
}

/// What this node sent its neighbours since it started. For tests and
/// measurements.
#[derive(Default)]
pub struct TrafficCounters {
    /// Copies of broadcasts and group messages sent, its own and others'.
    pub flood_copies: AtomicU64,
    /// Broadcasts and group messages put on a LoRa mesh.
    pub lora_floods: AtomicU64,
    /// Copies of packets for one device sent: direct messages, receipts, handshakes.
    pub direct_copies: AtomicU64,
    /// Bytes of routing updates sent.
    pub announce_bytes: AtomicU64,
    /// Frames dropped because a link's queue was full.
    pub dropped: AtomicU64,
}

impl TrafficCounters {
    pub fn add(counter: &AtomicU64, n: usize) {
        counter.fetch_add(n as u64, Ordering::Relaxed);
    }
}

/// What happened to an outbound TCP connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkEvent {
    /// The port refused: nothing listens there any more.
    Refused,
    /// The connection failed or timed out: the address may be out of reach.
    Unreachable,
    /// A dropped connection came back on the first try.
    Restarted,
}

pub type LinkEventSink = Arc<dyn Fn(SocketAddr, LinkEvent) + Send + Sync>;

struct BleLink {
    /// Inbound bytes for the link's reader task.
    tx: mpsc::Sender<Vec<u8>>,
    /// True when this device opened the link.
    outgoing: bool,
    opened: Instant,
    /// The platform says the link runs slowly (Bluetooth Long Range).
    slow: bool,
}

impl LinkManager {
    pub fn new(rt: Handle, hello: Frame) -> Self {
        Self {
            rt,
            hello: arc_swap::ArcSwap::new(hello),
            links: Mutex::new(HashMap::new()),
            delegate: Mutex::new(None),
            ble: Mutex::new(HashMap::new()),
            radios: lora::Radios::default(),
            events: Arc::new(std::sync::OnceLock::new()),
            traffic: TrafficCounters::default(),
        }
    }

    /// Where connection events are reported. Set once, at start.
    pub fn set_on_event(&self, sink: LinkEventSink) {
        let _ = self.events.set(sink);
    }

    /// Sends a frame. LoRa gives it `prio` on the air; other links send in order.
    pub fn send(&self, target: LinkTarget, frame: Frame, prio: Priority) {
        match target {
            LinkTarget::Tcp(addr) => self.send_tcp(addr, frame),
            LinkTarget::Ble(id) => self.send_ble(id, &frame),
            LinkTarget::Lora { radio, node } => {
                self.radios.send(radio, node, &frame[4..], prio);
            }
            LinkTarget::LoraCast(radio) => {
                self.radios.send(radio, lora::BROADCAST, &frame[4..], prio);
            }
        }
    }

    fn send_tcp(&self, addr: SocketAddr, frame: Frame) {
        let Ok(mut links) = self.links.lock() else { return };
        let mut frame = frame;
        if let Some(tx) = links.get(&addr) {
            match tx.try_send(frame) {
                Ok(()) => return,
                Err(TrySendError::Full(_)) => {
                    TrafficCounters::add(&self.traffic.dropped, 1);
                    return;
                }
                Err(TrySendError::Closed(f)) => {
                    links.remove(&addr);
                    frame = f;
                }
            }
        }
        let (tx, rx) = mpsc::channel(LINK_QUEUE);
        let _ = tx.try_send(frame);
        links.insert(addr, tx);
        self.rt.spawn(run_link(addr, rx, self.hello.load_full(), self.events.clone()));
    }

    /// Sends the full hello. LoRa gets its own slimmer hello from the node instead.
    pub fn send_hello(&self, target: LinkTarget) {
        if target.radio().is_none() {
            self.send(target, self.hello.load_full(), Priority::Low);
        }
    }

    fn delegate(&self) -> Option<Arc<dyn LinkDelegate>> {
        self.delegate.lock().ok().and_then(|d| d.clone())
    }

    pub fn set_delegate(&self, delegate: Arc<dyn LinkDelegate>) {
        if let Ok(mut d) = self.delegate.lock() {
            *d = Some(delegate);
        }
    }

    fn send_ble(&self, id: u32, frame: &[u8]) {
        let open = self.ble.lock().map(|b| b.contains_key(&id)).unwrap_or(false);
        if let (true, Some(d)) = (open, self.delegate()) {
            // A full platform queue drops the frame, as a full TCP queue does.
            if !d.send_frame(id, frame.to_vec()) {
                TrafficCounters::add(&self.traffic.dropped, 1);
            }
        }
    }

    /// Sends a voice frame ahead of other traffic. False when the link is gone or the platform's
    /// voice queue is full (the platform then drops its oldest voice instead of queueing more).
    pub fn send_ble_voice(&self, id: u32, frame: &[u8]) -> bool {
        let open = self.ble.lock().map(|b| b.contains_key(&id)).unwrap_or(false);
        match (open, self.delegate()) {
            (true, Some(d)) => d.send_voice(id, frame.to_vec()),
            _ => false,
        }
    }

    /// Tells the platform a call does (or no longer does) run over the link, so it can ask for
    /// low latency.
    pub fn set_ble_realtime(&self, id: u32, on: bool) {
        let open = self.ble.lock().map(|b| b.contains_key(&id)).unwrap_or(false);
        if let (true, Some(d)) = (open, self.delegate()) {
            d.link_realtime(id, on);
        }
    }

    /// The platform says the link switched to (or from) a slow mode such as Bluetooth Long Range.
    pub fn set_ble_slow(&self, id: u32, slow: bool) {
        if let Ok(mut ble) = self.ble.lock() {
            if let Some(l) = ble.get_mut(&id) {
                l.slow = slow;
            }
        }
    }

    pub fn ble_slow(&self, id: u32) -> bool {
        self.ble.lock().ok().and_then(|b| b.get(&id).map(|l| l.slow)).unwrap_or(false)
    }

    /// Registers a new Bluetooth link and sends our hello on it. Returns the inbound byte queue
    /// for the link's reader task, or None when the link id is taken or there are too many links.
    pub fn ble_opened(&self, id: u32, outgoing: bool) -> Option<mpsc::Receiver<Vec<u8>>> {
        let (tx, rx) = mpsc::channel(BLE_INBOUND_QUEUE);
        {
            let mut ble = self.ble.lock().ok()?;
            if ble.contains_key(&id) || ble.len() >= MAX_BLE_LINKS {
                return None;
            }
            ble.insert(id, BleLink { tx, outgoing, opened: Instant::now(), slow: false });
        }
        self.send_hello(LinkTarget::Ble(id));
        Some(rx)
    }

    /// Bytes from the platform. An overloaded or unknown link is closed.
    pub fn ble_data(&self, id: u32, data: Vec<u8>) {
        let ok = match self.ble.lock() {
            Ok(ble) => match ble.get(&id) {
                Some(link) => link.tx.try_send(data).is_ok(),
                None => return,
            },
            Err(_) => return,
        };
        if !ok {
            self.close_ble(id);
        }
    }

    /// The platform closed the link: ends its reader task.
    pub fn ble_closed(&self, id: u32) {
        if let Ok(mut ble) = self.ble.lock() {
            ble.remove(&id);
        }
    }

    /// The core is done with a link: forgets it and asks the platform to close it.
    pub fn close_ble(&self, id: u32) {
        let known = self.ble.lock().map(|mut b| b.remove(&id).is_some()).unwrap_or(false);
        if let (true, Some(d)) = (known, self.delegate()) {
            d.close_link(id);
        }
    }

    /// Asks the platform to close a link the core never took on.
    pub fn refuse_ble(&self, id: u32) {
        if let Some(d) = self.delegate() {
            d.close_link(id);
        }
    }

    pub fn ble_count(&self) -> usize {
        self.ble.lock().map(|b| b.len()).unwrap_or(0)
    }

    /// Whether this device opened the link (None: not open).
    pub fn ble_outgoing(&self, id: u32) -> Option<bool> {
        self.ble.lock().ok()?.get(&id).map(|l| l.outgoing)
    }

    /// Closes Bluetooth links older than `grace` that no neighbour uses: unidentified,
    /// duplicate or superseded by IP.
    pub fn gc_ble(&self, in_use: &HashSet<u32>, grace: Duration) {
        let idle: Vec<u32> = self
            .ble
            .lock()
            .map(|b| {
                b.iter()
                    .filter(|(id, l)| !in_use.contains(id) && l.opened.elapsed() >= grace)
                    .map(|(id, _)| *id)
                    .collect()
            })
            .unwrap_or_default();
        for id in idle {
            self.close_ble(id);
        }
    }

    pub fn set_hello(&self, hello: Frame) {
        self.hello.store(hello);
    }

    pub fn gc(&self) {
        if let Ok(mut links) = self.links.lock() {
            links.retain(|_, tx| !tx.is_closed());
        }
    }

    pub fn close_all(&self) {
        if let Ok(mut links) = self.links.lock() {
            links.clear();
        }
        let ids: Vec<u32> = self.ble.lock().map(|b| b.keys().copied().collect()).unwrap_or_default();
        for id in ids {
            self.close_ble(id);
        }
    }
}

/// One outbound connection: our hello, then frames in order until idle for LINK_IDLE.
///
/// The far end never writes on it, so reading only notices it closing. Its reader keeps a link
/// open longer than LINK_IDLE, so a close means its app stopped or crashed (or a frame failed):
/// one reconnect then tells "restarted" from "gone". Each outcome is reported.
async fn run_link(
    addr: SocketAddr,
    mut rx: mpsc::Receiver<Frame>,
    hello: Frame,
    events: Arc<std::sync::OnceLock<LinkEventSink>>,
) {
    let Some((mut read, mut write)) = connect(addr, &hello, &events).await else { return };
    let mut reconnected: Option<Instant> = None;
    let mut buf = [0u8; 256];
    loop {
        // A frame that couldn't be written: retried once on a fresh connection.
        let failed = tokio::select! {
            next = timeout(LINK_IDLE, rx.recv()) => match next {
                Ok(Some(frame)) => match write.write_all(&frame).await {
                    Ok(()) => continue,
                    Err(_) => Some(frame),
                },
                _ => return,
            },
            n = read.read(&mut buf) => match n {
                Ok(n) if n > 0 => continue,
                _ => None,
            },
        };
        // At most one reconnect a minute: a peer that keeps closing on us isn't probed in a loop.
        if reconnected.is_some_and(|t| t.elapsed() < LINK_IDLE) {
            return;
        }
        reconnected = Some(Instant::now());
        let Some((r, w)) = connect(addr, &hello, &events).await else { return };
        report(&events, addr, LinkEvent::Restarted);
        (read, write) = (r, w);
        if let Some(frame) = failed {
            if write.write_all(&frame).await.is_err() {
                return;
            }
        }
    }
}

fn report(events: &std::sync::OnceLock<LinkEventSink>, addr: SocketAddr, event: LinkEvent) {
    if let Some(sink) = events.get() {
        sink(addr, event);
    }
}

/// Connects and sends our hello. A failure is reported as refused or unreachable.
async fn connect(
    addr: SocketAddr,
    hello: &Frame,
    events: &std::sync::OnceLock<LinkEventSink>,
) -> Option<(tokio::net::tcp::OwnedReadHalf, tokio::net::tcp::OwnedWriteHalf)> {
    let stream = match timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => {
            let refused = e.kind() == std::io::ErrorKind::ConnectionRefused;
            report(events, addr, if refused { LinkEvent::Refused } else { LinkEvent::Unreachable });
            return None;
        }
        Err(_) => {
            report(events, addr, LinkEvent::Unreachable);
            return None;
        }
    };
    let _ = stream.set_nodelay(true);
    let (read, mut write) = stream.into_split();
    write.write_all(hello).await.ok()?;
    Some((read, write))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Hello;

    fn hello_frame(name: &str) -> Vec<u8> {
        let h = Hello { peer_id: "a".repeat(32), name: name.into(), port: 1, meta: Default::default(), status: Default::default() };
        encode_wire(&Wire::Hello(h)).unwrap().to_vec()
    }

    #[test]
    fn frames_reassemble_from_any_chunking() {
        let stream: Vec<u8> = [hello_frame("one"), hello_frame("two")].concat();
        // One byte at a time.
        let mut buf = Vec::new();
        let mut names = Vec::new();
        for b in &stream {
            buf.push(*b);
            while let Some(Wire::Hello(h)) = take_frame(&mut buf).unwrap() {
                names.push(h.name);
            }
        }
        assert_eq!(names, ["one", "two"]);
        assert!(buf.is_empty());
        // Both frames in one chunk.
        let mut buf = stream.clone();
        assert!(matches!(take_frame(&mut buf), Ok(Some(Wire::Hello(_)))));
        assert!(matches!(take_frame(&mut buf), Ok(Some(Wire::Hello(_)))));
        assert!(matches!(take_frame(&mut buf), Ok(None)));
    }

    #[test]
    fn bad_frames_poison_the_stream() {
        let mut too_big = ((MAX_FRAME_BYTES + 1) as u32).to_be_bytes().to_vec();
        assert!(take_frame(&mut too_big).is_err());
        let mut empty = 0u32.to_be_bytes().to_vec();
        assert!(take_frame(&mut empty).is_err());
        let mut junk = [3u32.to_be_bytes().to_vec(), vec![0xc1, 0xc1, 0xc1]].concat();
        assert!(take_frame(&mut junk).is_err());
    }
}
