//! A connection after the key exchange. Three threads share the work so that the network, the
//! encryption and the disk overlap: one reads and decrypts, one writes, and the session in
//! between encrypts and handles files.

use crate::{
    endpoint::{random, random_id, Os},
    error::{Error, Result},
    network::{upgrade_frame, Crypto, Step, Switch, BEARABLE, PATIENCE, REPLY},
    proto::*,
    secure::{Keys, Sealer},
    wire::{read_frame, write_frame, Closer, Link, LinkRead, MAX_FRAME, MAX_PLAIN_FRAME},
    Control,
};
use bytes::Bytes;
use prost::Message;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::Write,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError, TrySendError},
        Arc, Mutex, PoisonError,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Android ends a connection that says nothing for a while, even during a transfer.
const KEEP_ALIVE: Duration = Duration::from_secs(5);
/// Nothing at all from the other side for this long: it's gone.
const IDLE: Duration = Duration::from_secs(60);
/// Waiting frames in each direction. At 64 KB each this is 2 MB: enough to keep Wi-Fi busy.
const QUEUE: usize = 32;
/// Frames ahead of a slow connection, so that progress shows what has really gone out.
const QUEUE_SLOW: usize = 2;
/// For both sides to finish with the old connection when changing to a new one.
const MOVE: Duration = Duration::from_secs(15);
const TICK: Duration = Duration::from_millis(100);
/// Limits on the small messages that set up a transfer.
const MAX_MESSAGE: usize = 1024 * 1024;
const MAX_MESSAGES: usize = 8;

pub(crate) struct Chunk {
    pub id: i64,
    pub offset: i64,
    pub body: Bytes,
    pub last: bool,
}

pub(crate) enum Msg {
    Share(Box<ShareV1>),
    Chunk(Chunk),
}

type WriteHalf = Box<dyn Write + Send>;
type ReadHalf = Box<dyn LinkRead>;

/// For the writing thread.
enum Out {
    Frame(Vec<u8>),
    /// Says goodbye to the old connection, and carries on with this one.
    Move(WriteHalf),
}

pub(crate) struct Conn {
    seal: Sealer,
    crypto: Crypto,
    out: Option<SyncSender<Out>>,
    /// Frames queued and not written yet.
    waiting: Arc<AtomicUsize>,
    writer: Option<JoinHandle<Option<WriteHalf>>>,
    inbox: Receiver<Result<OfflineFrame>>,
    close: Closer,
    /// What `close` closes: the connection, and the one it moved to.
    closers: Arc<Mutex<Vec<Closer>>>,
    ctl: Arc<Control>,
    /// Arrived while this side was busy with something else.
    pending: VecDeque<Msg>,
    /// Set if the connection started over Bluetooth.
    switch: Option<Switch>,
    /// Hands the reading thread the new connection.
    next_read: Sender<(ReadHalf, Crypto)>,
    /// The other side is done with the old connection: writing, then reading.
    peer_last_write: bool,
    peer_safe: bool,
    /// Between our last message on the old connection and the first on the new one.
    moving: bool,
    messages: HashMap<i64, Vec<u8>>,
    /// Payloads that are files. Small ones may arrive marked as messages.
    files: HashSet<i64>,
    said_hello: Instant,
}

impl Conn {
    /// Both sides accept the connection, still unencrypted, and encryption starts.
    /// `sender_id` is the sending device's endpoint id, `own_id` this one's.
    pub fn start(
        mut link: Link,
        keys: &Keys,
        os: Os,
        sender_id: String,
        own_id: String,
        ctl: Arc<Control>,
        deadline: Instant,
    ) -> Result<Self> {
        let accept = OfflineFrame::with(frame::CONNECTION_RESPONSE, |v| {
            v.connection_response = Some(ConnectionResponse {
                status: Some(0),
                response: Some(RESPONSE_ACCEPT),
                os_info: Some(OsInfo { os_type: Some(os.wire()) }),
            });
        });
        write_frame(&mut link.write, &accept.encode_to_vec())?;
        loop {
            let data = read_frame(&mut *link.read, MAX_PLAIN_FRAME, deadline)?;
            let v1 = OfflineFrame::decode(data).ok().and_then(|f| f.v1).ok_or(Error::Protocol("bad response"))?;
            match v1.frame_type {
                Some(frame::CONNECTION_RESPONSE) => {
                    if v1.connection_response.and_then(|r| r.response) != Some(RESPONSE_ACCEPT) {
                        return Err(Error::Declined);
                    }
                    break;
                }
                Some(frame::KEEP_ALIVE) => {}
                _ => return Err(Error::Protocol("expected a connection response")),
            }
        }
        Self::encrypted(link, keys, [sender_id, own_id], ctl)
    }

    fn encrypted(link: Link, keys: &Keys, [sender_id, own_id]: [String; 2], ctl: Arc<Control>) -> Result<Self> {
        let (seal, mut open) = keys.split()?;
        let Link { mut read, mut write, close: old, bluetooth, .. } = link;
        let switch = bluetooth.map(|n| Switch::new(n, sender_id, own_id, !keys.server));
        let closers = Arc::new(Mutex::new(vec![old.clone()]));
        let all = closers.clone();
        let close: Closer = Arc::new(move || {
            all.lock().unwrap_or_else(PoisonError::into_inner).iter().for_each(|c| c());
        });
        let (next_read, next) = channel::<(ReadHalf, Crypto)>();
        let mut next = switch.is_some().then_some(next);

        let (in_tx, inbox) = sync_channel(QUEUE);
        let spawn = |name: &str| thread::Builder::new().name(format!("quickshare-{name}"));
        let mut crypto = Crypto::Kept;
        spawn("read")
            .spawn(move || loop {
                let frame = read_frame(&mut *read, MAX_FRAME, Instant::now() + IDLE).and_then(|d| match crypto {
                    Crypto::Kept => open.open(d),
                    Crypto::LeftToNetwork => OfflineFrame::decode(d).map_err(|_| Error::Protocol("unreadable frame")),
                });
                let stop = frame.is_err();
                let moves = frame.as_ref().is_ok_and(|f| f.upgrade_event() == Some(upgrade::SAFE_TO_CLOSE));
                if in_tx.send(frame).is_err() || stop {
                    return;
                }
                // That was the last message here. The next one comes over the new connection.
                if let Some(next) = moves.then(|| next.take()).flatten() {
                    match next.recv() {
                        Ok(r) => (read, crypto) = r,
                        Err(_) => return,
                    }
                }
            })
            .map_err(|_| Error::Internal)?;

        let (out, out_rx) = sync_channel::<Out>(QUEUE + 1);
        let on_error = close.clone();
        let waiting = Arc::new(AtomicUsize::new(0));
        let written = waiting.clone();
        let writer = spawn("write")
            .spawn(move || {
                for o in out_rx {
                    match o {
                        Out::Frame(f) => {
                            if write_frame(&mut write, &f).is_err() {
                                on_error();
                                return None;
                            }
                            written.fetch_sub(1, Ordering::Relaxed);
                        }
                        Out::Move(new) => {
                            // This one isn't encrypted: it isn't part of the numbered messages.
                            let _ = write_frame(&mut write, &goodbye().encode_to_vec());
                            old();
                            write = new;
                        }
                    }
                }
                Some(write)
            })
            .map_err(|_| Error::Internal)?;

        Ok(Self {
            seal,
            crypto: Crypto::Kept,
            out: Some(out),
            waiting,
            writer: Some(writer),
            inbox,
            close,
            closers,
            ctl,
            pending: VecDeque::new(),
            switch,
            next_read,
            peer_last_write: false,
            peer_safe: false,
            moving: false,
            messages: HashMap::new(),
            files: HashSet::new(),
            said_hello: Instant::now(),
        })
    }

    pub fn expect_file(&mut self, id: i64) {
        self.files.insert(id);
    }

    /// Queues one frame, waiting while the network catches up.
    pub fn send(&mut self, f: &OfflineFrame) -> Result<()> {
        // First, because a frame that has its number must go out, even if this is cancelled.
        self.wait_for_room()?;
        let data = self.encode(f)?;
        // Before sending, or the writer could subtract first.
        self.waiting.fetch_add(1, Ordering::Relaxed);
        self.queue(Out::Frame(data))
    }

    fn encode(&mut self, f: &OfflineFrame) -> Result<Vec<u8>> {
        match self.crypto {
            Crypto::Kept => self.seal.seal(f),
            Crypto::LeftToNetwork => Ok(f.encode_to_vec()),
        }
    }

    fn wait_for_room(&mut self) -> Result<()> {
        let most = if self.is_slow() { QUEUE_SLOW } else { QUEUE };
        loop {
            if self.writer.as_ref().is_none_or(JoinHandle::is_finished) {
                return Err(self.why_lost());
            }
            if self.waiting.load(Ordering::Relaxed) < most {
                return Ok(());
            }
            if self.ctl.cancelled() {
                return Err(Error::Cancelled);
            }
            // The queue holds far more than 2 ms of data, so this never leaves the network idle.
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// There is room: for the frames, as counted, and for the one change of network.
    fn queue(&mut self, data: Out) -> Result<()> {
        match self.out.as_ref().ok_or(Error::Lost)?.try_send(data) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(Error::Internal),
            Err(TrySendError::Disconnected(_)) => Err(self.why_lost()),
        }
    }

    /// The connection broke while sending. The other side may have said why first.
    fn why_lost(&mut self) -> Error {
        let until = Instant::now() + Duration::from_millis(500);
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            let Ok(Ok(f)) = self.inbox.recv_timeout(left) else { break };
            if let Err(e) = self.handle(f) {
                return e;
            }
        }
        Error::Lost
    }

    /// A Quick Share message. Android sends the message and the end mark as two chunks.
    pub fn share(&mut self, frame_type: i32, fill: impl FnOnce(&mut ShareV1)) -> Result<()> {
        let body = Bytes::from(ShareFrame::with(frame_type, fill).encode_to_vec());
        let len = i64::try_from(body.len()).map_err(|_| Error::Internal)?;
        let id = random_id()?;
        self.send(&chunk(id, PAYLOAD_BYTES, len, 0, 0, Some(body)))?;
        self.send(&chunk(id, PAYLOAD_BYTES, len, len, 1, None))
    }

    /// The exchange that phones on the same Google account recognise each other by. We can't, so
    /// it only has to look right.
    pub fn paired_key(&mut self, qr_signature: Option<Vec<u8>>) -> Result<()> {
        let data = PairedKeyEncryption {
            signed_data: Some(random::<72>()?.to_vec()),
            secret_id_hash: Some(random::<6>()?.to_vec()),
            qr_code_handshake_data: qr_signature,
        };
        self.share(share::PAIRED_KEY_ENCRYPTION, |v| v.paired_key_encryption = Some(data))
    }

    /// The next message, waiting until `deadline`.
    pub fn next(&mut self, deadline: Instant) -> Result<Msg> {
        loop {
            if let Some(m) = self.poll(TICK)? {
                return Ok(m);
            }
            if Instant::now() > deadline {
                return Err(Error::TimedOut);
            }
        }
    }

    /// Like `next`, but gives up after `wait`. Also keeps the connection alive, so call it often.
    pub fn poll(&mut self, wait: Duration) -> Result<Option<Msg>> {
        if self.pending.is_empty() {
            self.work(wait)?;
        }
        Ok(self.pending.pop_front())
    }

    /// Everything but reading messages, which go to `pending`.
    fn work(&mut self, wait: Duration) -> Result<()> {
        if self.ctl.cancelled() {
            return Err(Error::Cancelled);
        }
        if self.out.is_some() {
            if self.said_hello.elapsed() > KEEP_ALIVE {
                self.keep_alive(false)?;
            }
            if let Some(step) = self.switch.as_mut().and_then(|s| s.steps.try_recv().ok()) {
                self.step(step)?;
            }
            if let Some(s) = &mut self.switch {
                if !s.working && !s.done && s.asked.is_some_and(|t| t.elapsed() > REPLY) {
                    s.offer_instead();
                }
            }
        }
        let m = self.receive(wait)?;
        self.pending.extend(m);
        Ok(())
    }

    fn receive(&mut self, wait: Duration) -> Result<Option<Msg>> {
        let f = if wait.is_zero() {
            self.inbox.try_recv().map_err(|e| match e {
                TryRecvError::Empty => RecvTimeoutError::Timeout,
                TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
            })
        } else {
            self.inbox.recv_timeout(wait)
        };
        match f {
            Ok(f) => self.handle(f?),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(Error::Lost),
        }
    }

    fn keep_alive(&mut self, ack: bool) -> Result<()> {
        self.said_hello = Instant::now();
        self.send(&OfflineFrame::with(frame::KEEP_ALIVE, |v| v.keep_alive = Some(KeepAlive { ack: Some(ack) })))
    }

    fn handle(&mut self, f: OfflineFrame) -> Result<Option<Msg>> {
        let Some(v1) = f.v1 else { return Ok(None) };
        match v1.frame_type {
            Some(frame::PAYLOAD_TRANSFER) => self.payload(v1.payload_transfer.unwrap_or_default()),
            Some(frame::KEEP_ALIVE) => {
                if self.out.is_some() && !self.moving && v1.keep_alive.and_then(|k| k.ack) != Some(true) {
                    self.keep_alive(true)?;
                }
                Ok(None)
            }
            Some(frame::DISCONNECTION) => Err(Error::Lost),
            Some(frame::UPGRADE) => self.upgrade(v1.upgrade.unwrap_or_default()).map(|()| None),
            // Whatever Google adds later.
            _ => Ok(None),
        }
    }

    // ---- from Bluetooth to Wi-Fi ----

    /// Still on the slow connection it started with.
    pub fn is_slow(&self) -> bool {
        self.switch.as_ref().is_some_and(|s| !s.done)
    }

    /// Receiving: makes a network and offers it, or asks the other device for one. `mediums` and
    /// `direct_types` are what that can join, and `role` what it can make. True if it was asked.
    pub fn find_network(
        &mut self,
        total: u64,
        mediums: &[i32],
        direct_types: &[i32],
        role: &MediumRole,
    ) -> Result<bool> {
        let Some(s) = &mut self.switch else { return Ok(false) };
        s.optional = total <= BEARABLE;
        match s.ask(mediums, direct_types, role) {
            Some(path) => {
                self.send(&upgrade_frame(upgrade::PATH_REQUEST, |u| u.path = Some(path)))?;
                Ok(true)
            }
            None => {
                s.offer(mediums, direct_types);
                Ok(false)
            }
        }
    }

    /// Sending: waits until the connection is a fast one, or the files can go without.
    pub fn wait_for_network(&mut self, total: u64) -> Result<()> {
        let Some(s) = &mut self.switch else { return Ok(()) };
        s.optional = total <= BEARABLE;
        let (optional, until) = (s.optional, Instant::now() + s.patience());
        while self.is_slow() {
            // The other device may give up first, and hangs up then.
            self.work(TICK).map_err(|e| if e == Error::Lost { Error::NoLink } else { e })?;
            if Instant::now() > until {
                return if optional { Ok(()) } else { Err(Error::NoLink) };
            }
        }
        Ok(())
    }

    /// The other side's messages about changing networks.
    fn upgrade(&mut self, u: Upgrade) -> Result<()> {
        let Some(s) = &mut self.switch else { return Ok(()) };
        match u.event {
            // Too late once everything is sent: the files are there already.
            Some(upgrade::PATH_AVAILABLE) if self.out.is_some() => s.offered(u.path.unwrap_or_default()),
            Some(upgrade::PATH_REQUEST) if self.out.is_some() => {
                let path = u.path.unwrap_or_default();
                if !s.asked_for(path.medium, path.request.unwrap_or_default()) {
                    self.send(&upgrade_frame(upgrade::FAILURE, |u| {
                        u.path = Some(UpgradePath { medium: path.medium, ..Default::default() });
                    }))?;
                }
            }
            Some(upgrade::FAILURE) if s.asked.is_some() => {
                if !s.working && !s.done {
                    s.offer_instead();
                }
            }
            Some(upgrade::FAILURE) if s.working => match s.offers.pop() {
                Some(next) => self.send(&upgrade_frame(upgrade::PATH_AVAILABLE, |u| u.path = Some(next)))?,
                None if s.optional => s.working = false,
                None => return Err(Error::NoLink),
            },
            Some(upgrade::LAST_WRITE) => self.peer_last_write = true,
            Some(upgrade::SAFE_TO_CLOSE) if self.moving && !self.peer_safe => self.peer_safe = true,
            Some(upgrade::SAFE_TO_CLOSE) => return Err(Error::Protocol("left a connection that is in use")),
            _ => {}
        }
        Ok(())
    }

    /// News from the thread that makes or joins the network.
    fn step(&mut self, step: Step) -> Result<()> {
        let Some(s) = &mut self.switch else { return Ok(()) };
        match step {
            Step::Offer(mut offers) => {
                let first = offers.pop();
                s.offers = offers;
                self.send(&upgrade_frame(upgrade::PATH_AVAILABLE, |u| u.path = first))
            }
            Step::Ready(link, crypto) => self.move_to(link, crypto),
            Step::Failed => {
                s.working = false;
                // The other device gets as long again for its next offer.
                s.asked = s.asked.map(|_| Instant::now());
                match s.trying.take() {
                    // The other device may have another way.
                    Some(path) => self.send(&upgrade_frame(upgrade::FAILURE, |u| {
                        u.path = Some(UpgradePath { medium: path.medium, ..Default::default() });
                    })),
                    None if s.optional => Ok(()),
                    None => Err(Error::NoLink),
                }
            }
        }
    }

    /// Carries on over `link`, with the same keys and numbering if still encrypted, so nothing may be lost, repeated
    /// or overtaken: each side finishes writing, confirms that it has read everything, and only
    /// then uses the new connection.
    fn move_to(&mut self, link: Link, crypto: Crypto) -> Result<()> {
        let Link { read, write, close, .. } = link;
        self.closers.lock().unwrap_or_else(PoisonError::into_inner).push(close);
        self.send(&upgrade_frame(upgrade::LAST_WRITE, |_| {}))?;
        self.moving = true;
        let until = Instant::now() + MOVE;
        let mut confirmed = false;
        while !(confirmed && self.peer_safe) {
            if self.peer_last_write && !confirmed {
                self.send(&upgrade_frame(upgrade::SAFE_TO_CLOSE, |_| {}))?;
                confirmed = true;
            }
            let m = self.receive(Duration::from_millis(20))?;
            self.pending.extend(m);
            if Instant::now() > until {
                return Err(Error::Lost);
            }
        }
        self.next_read.send((read, crypto)).map_err(|_| Error::Lost)?;
        self.queue(Out::Move(write))?;
        self.crypto = crypto;
        self.moving = false;
        if let Some(s) = &mut self.switch {
            (s.working, s.done) = (false, true);
        }
        Ok(())
    }

    fn payload(&mut self, p: PayloadTransfer) -> Result<Option<Msg>> {
        if p.packet_type == Some(PACKET_CONTROL) {
            return match p.control.and_then(|c| c.event) {
                Some(CONTROL_CANCELED | CONTROL_ERROR) => Err(Error::PeerCancelled),
                _ => Ok(None),
            };
        }
        let (Some(h), Some(c)) = (p.header, p.chunk) else { return Ok(None) };
        let id = h.id.ok_or(Error::Protocol("payload without an id"))?;
        let offset = c.offset.unwrap_or(0);
        let last = c.flags.unwrap_or(0) & LAST_CHUNK != 0;
        let body = c.body.unwrap_or_default();

        if h.payload_type == Some(PAYLOAD_FILE) || self.files.contains(&id) {
            return Ok(Some(Msg::Chunk(Chunk { id, offset, body, last })));
        }
        if h.payload_type != Some(PAYLOAD_BYTES) {
            return Ok(None);
        }
        if !self.messages.contains_key(&id) && self.messages.len() >= MAX_MESSAGES {
            return Err(Error::Protocol("too many messages at once"));
        }
        let buf = self.messages.entry(id).or_default();
        if usize::try_from(offset) != Ok(buf.len()) || buf.len() + body.len() > MAX_MESSAGE {
            return Err(Error::Protocol("message out of order or too long"));
        }
        buf.extend_from_slice(&body);
        if !last {
            return Ok(None);
        }
        let data = self.messages.remove(&id).unwrap_or_default();
        let v1 = ShareFrame::decode(data.as_slice())
            .map_err(|_| Error::Protocol("unreadable message"))?
            .v1
            .unwrap_or_default();
        if v1.frame_type == Some(share::CANCEL) {
            return Err(Error::PeerCancelled);
        }
        Ok(Some(Msg::Share(Box::new(v1))))
    }

    /// Waits until everything queued has been handed to the network.
    fn flush(&mut self, max: Duration) -> Option<WriteHalf> {
        self.out = None;
        let writer = self.writer.take()?;
        let until = Instant::now() + max;
        while !writer.is_finished() {
            if self.ctl.cancelled() && max > Duration::from_secs(2) || Instant::now() > until {
                (self.close)();
            }
            thread::sleep(Duration::from_millis(10));
        }
        writer.join().ok().flatten()
    }

    /// Everything is sent: waits for the other side to hang up, its way of saying it has it all.
    pub fn wait_for_goodbye(mut self, max: Duration) -> Result<()> {
        // Both sides must agree on which connection the last message is on.
        let until = Instant::now() + PATIENCE;
        while self.switch.as_ref().is_some_and(|s| s.working) && Instant::now() < until {
            self.work(TICK)?;
        }
        let Some(mut write) = self.flush(Duration::from_secs(60)) else {
            return Err(if self.ctl.cancelled() { Error::Cancelled } else { self.why_lost() });
        };
        let until = Instant::now() + max;
        while Instant::now() < until {
            match self.poll(TICK) {
                Ok(_) => {}
                Err(Error::Lost) => return Ok(()),
                Err(e) => return Err(e),
            }
        }
        let bye = self.encode(&goodbye())?;
        let _ = write_frame(&mut write, &bye);
        Err(Error::Unconfirmed)
    }

    /// Ends the connection politely, telling the other side if it was cancelled here.
    pub fn end(mut self, cancelled: bool) {
        if cancelled {
            self.ctl.clear_cancel();
            let _ = self.share(share::CANCEL, |_| {});
        }
        let _ = self.send(&goodbye());
        self.flush(Duration::from_secs(2));
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        (self.close)();
    }
}

fn goodbye() -> OfflineFrame {
    OfflineFrame::with(frame::DISCONNECTION, |v| v.disconnection = Some(Disconnection {}))
}

pub(crate) fn chunk(id: i64, kind: i32, total: i64, offset: i64, flags: i32, body: Option<Bytes>) -> OfflineFrame {
    OfflineFrame::with(frame::PAYLOAD_TRANSFER, |v| {
        v.payload_transfer = Some(PayloadTransfer {
            packet_type: Some(PACKET_DATA),
            header: Some(PayloadHeader {
                id: Some(id),
                payload_type: Some(kind),
                total_size: Some(total),
                is_sensitive: Some(false),
                file_name: None,
            }),
            chunk: Some(PayloadChunk { flags: Some(flags), offset: Some(offset), body, index: None }),
            control: None,
        });
    })
}
