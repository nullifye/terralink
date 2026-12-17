//! A connection after the key exchange. Three threads share the work so that the network, the
//! encryption and the disk overlap: one reads and decrypts, one writes, and the session in
//! between encrypts and handles files.

use crate::{
    endpoint::{random, random_id, Os},
    error::{Error, Result},
    proto::*,
    secure::{Keys, Sealer},
    wire::{read_frame, write_frame, Closer, Link, MAX_FRAME, MAX_PLAIN_FRAME},
    Control,
};
use bytes::Bytes;
use prost::Message;
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    sync::{
        mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError},
        Arc,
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

pub(crate) struct Conn {
    seal: Sealer,
    out: Option<SyncSender<Vec<u8>>>,
    writer: Option<JoinHandle<Option<WriteHalf>>>,
    inbox: Receiver<Result<OfflineFrame>>,
    close: Closer,
    ctl: Arc<Control>,
    messages: HashMap<i64, Vec<u8>>,
    /// Payloads that are files. Small ones may arrive marked as messages.
    files: HashSet<i64>,
    said_hello: Instant,
}

impl Conn {
    /// Both sides accept the connection, still unencrypted, and encryption starts.
    pub fn start(mut link: Link, keys: &Keys, os: Os, ctl: Arc<Control>, deadline: Instant) -> Result<Self> {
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
        Self::encrypted(link, keys, ctl)
    }

    fn encrypted(link: Link, keys: &Keys, ctl: Arc<Control>) -> Result<Self> {
        let (seal, mut open) = keys.split()?;
        let Link { mut read, mut write, close } = link;

        let (in_tx, inbox) = sync_channel(QUEUE);
        let spawn = |name: &str| thread::Builder::new().name(format!("quickshare-{name}"));
        spawn("read")
            .spawn(move || loop {
                let frame = read_frame(&mut *read, MAX_FRAME, Instant::now() + IDLE).and_then(|d| open.open(d));
                let stop = frame.is_err();
                if in_tx.send(frame).is_err() || stop {
                    return;
                }
            })
            .map_err(|_| Error::Internal)?;

        let (out, out_rx) = sync_channel::<Vec<u8>>(QUEUE);
        let on_error = close.clone();
        let writer = spawn("write")
            .spawn(move || {
                for frame in out_rx {
                    if write_frame(&mut write, &frame).is_err() {
                        on_error();
                        return None;
                    }
                }
                Some(write)
            })
            .map_err(|_| Error::Internal)?;

        Ok(Self {
            seal,
            out: Some(out),
            writer: Some(writer),
            inbox,
            close,
            ctl,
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
        let mut data = self.seal.seal(f)?;
        loop {
            match self.out.as_ref().ok_or(Error::Lost)?.try_send(data) {
                Ok(()) => return Ok(()),
                Err(TrySendError::Full(back)) => data = back,
                Err(TrySendError::Disconnected(_)) => return Err(self.why_lost()),
            }
            if self.ctl.cancelled() {
                return Err(Error::Cancelled);
            }
            // The queue holds far more than 2 ms of data, so this never leaves the network idle.
            thread::sleep(Duration::from_millis(2));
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
        if self.ctl.cancelled() {
            return Err(Error::Cancelled);
        }
        if self.out.is_some() && self.said_hello.elapsed() > KEEP_ALIVE {
            self.keep_alive(false)?;
        }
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
                if self.out.is_some() && v1.keep_alive.and_then(|k| k.ack) != Some(true) {
                    self.keep_alive(true)?;
                }
                Ok(None)
            }
            Some(frame::DISCONNECTION) => Err(Error::Lost),
            // Offers to change networks, and whatever Google adds later.
            _ => Ok(None),
        }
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
        let bye = self.seal.seal(&goodbye())?;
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
