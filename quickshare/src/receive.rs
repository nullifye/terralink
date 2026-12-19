//! Receiving: waits for connections while switched on, and asks before saving anything.

use crate::{
    ble::{self, BleAdvert},
    conn::{Chunk, Conn, Msg},
    endpoint::{clean_label, EndpointInfo, Profile},
    error::{Error, Result},
    files::{clean_name, Sink, Storage},
    network::{Network, BEARABLE, PATIENCE, REPLY, SMALL},
    proto::*,
    text::link_title,
    ukey,
    wire::{read_frame, Link, MAX_PLAIN_FRAME},
    Control, Event, Events, FileInfo, Meter, TextInfo, MAX_FILE_BYTES,
};
use prost::Message;
use std::{
    collections::HashMap,
    io::{self, Write},
    net::{Ipv4Addr, Ipv6Addr, TcpListener},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

/// From connecting to saying which files: quick for an honest device.
const SETUP: Duration = Duration::from_secs(20);
/// How long the question stays open. Phones give up at about the same time.
const ASK: Duration = Duration::from_secs(60);
/// Connections that haven't offered files yet.
const MAX_WAITING: usize = 4;
const MAX_FILES: usize = 1000;
/// Other apps can send several texts at once. They stay in memory, so there is a limit on all of them.
const MAX_TEXTS: usize = 10;
const MAX_TEXT_TOTAL: u64 = 1 << 20;

struct Shared {
    profile: Profile,
    storage: Arc<dyn Storage>,
    events: Arc<dyn Events>,
    stop: AtomicBool,
    next_id: AtomicU64,
    waiting: AtomicUsize,
    /// A question is open or files are moving, in either direction.
    busy: Arc<AtomicBool>,
    sessions: Mutex<HashMap<u64, Arc<Control>>>,
}

/// Switched-on receiving. Dropping it, or `stop`, ends it and any transfer in progress.
pub struct Receiver {
    shared: Arc<Shared>,
    port: u16,
    txt: String,
    advert: Mutex<Option<BleAdvert>>,
}

impl Receiver {
    pub fn start(profile: Profile, storage: Arc<dyn Storage>, events: Arc<dyn Events>) -> Result<Self> {
        Self::start_sharing(profile, storage, events, Arc::default())
    }

    /// `busy` is shared with whatever else must not run at the same time.
    pub(crate) fn start_sharing(
        profile: Profile,
        storage: Arc<dyn Storage>,
        events: Arc<dyn Events>,
        busy: Arc<AtomicBool>,
    ) -> Result<Self> {
        let (listeners, port) = listen().map_err(|_| Error::Internal)?;
        let txt = profile.txt()?;
        let shared = Arc::new(Shared {
            profile,
            storage,
            events,
            stop: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            waiting: AtomicUsize::new(0),
            busy,
            sessions: Mutex::new(HashMap::new()),
        });
        let s = shared.clone();
        thread::Builder::new()
            .name("quickshare-accept".into())
            .spawn(move || {
                while !s.stop.load(Ordering::Relaxed) {
                    let mut quiet = true;
                    for (stream, from) in listeners.iter().filter_map(|l| l.accept().ok()) {
                        quiet = false;
                        s.events.debug(0, &format!("connection from {from}"));
                        match Link::tcp(stream) {
                            Ok(link) => Shared::accept(&s, || Ok(link)),
                            Err(e) => s.events.debug(0, &format!("unusable connection: {e}")),
                        }
                    }
                    if quiet {
                        thread::sleep(Duration::from_millis(200));
                    }
                }
            })
            .map_err(|_| Error::Internal)?;
        Ok(Self { shared, port, txt, advert: Mutex::default() })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The mDNS instance name and TXT value to announce, under `SERVICE_TYPE`.
    pub fn announcement(&self) -> (String, String) {
        (self.shared.profile.service_name(), self.txt.clone())
    }

    /// Takes a Bluetooth channel that another device opened. `network` is for moving to Wi-Fi.
    pub fn accept_bluetooth(&self, channel: Link, network: Arc<dyn Network>) {
        let Some(full) = self.advert.lock().ok().and_then(|a| a.as_ref().map(|a| a.full.clone())) else { return };
        Shared::accept(&self.shared, move || ble::serve(channel, network, &full));
    }

    /// What to announce over Bluetooth. `psm` is the number of the channel that takes connections.
    pub fn bluetooth_advert(&self, psm: u16) -> Result<BleAdvert> {
        let p = &self.shared.profile;
        let a = BleAdvert::new(&p.endpoint_id, &p.endpoint_info()?, psm)?;
        if let Ok(mut advert) = self.advert.lock() {
            *advert = Some(a.clone());
        }
        Ok(a)
    }

    pub fn answer(&self, id: u64, accept: bool) {
        if let Some(c) = self.shared.session(id) {
            c.answer(accept);
        }
    }

    pub fn cancel(&self, id: u64) {
        if let Some(c) = self.shared.session(id) {
            c.cancel();
        }
    }

    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Ok(s) = self.shared.sessions.lock() {
            s.values().for_each(|c| c.cancel());
        }
    }
}

/// One port for IPv4 and IPv6: phones use either. Elsewhere one IPv6 socket takes both, but
/// Windows needs two.
fn listen() -> io::Result<(Vec<TcpListener>, u16)> {
    let both = if cfg!(windows) { None } else { TcpListener::bind((Ipv6Addr::UNSPECIFIED, 0)).ok() };
    let first = both.map_or_else(|| TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)), Ok)?;
    let port = first.local_addr()?.port();
    let mut all = vec![first];
    if cfg!(windows) {
        all.extend(TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)));
    }
    for l in &all {
        l.set_nonblocking(true)?;
    }
    Ok((all, port))
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Shared {
    fn session(&self, id: u64) -> Option<Arc<Control>> {
        self.sessions.lock().ok()?.get(&id).cloned()
    }

    /// `open` finishes the connection, on the new thread. Dropping it closes the connection.
    fn accept(this: &Arc<Self>, open: impl FnOnce() -> Result<Link> + Send + 'static) {
        if this.waiting.fetch_add(1, Ordering::Relaxed) >= MAX_WAITING {
            this.waiting.fetch_sub(1, Ordering::Relaxed);
            return;
        }
        let id = this.next_id.fetch_add(1, Ordering::Relaxed);
        let ctl = Arc::new(Control::default());
        if let Ok(mut s) = this.sessions.lock() {
            s.insert(id, ctl.clone());
        }
        let s = this.clone();
        let spawned = thread::Builder::new().name("quickshare-receive".into()).spawn(move || {
            let mut session = Session { id, shared: &s, ctl, waiting: true, asked: false };
            let result = open().and_then(|link| session.run(link));
            s.events.debug(id, &format!("ended: {result:?}"));
            let asked = session.asked;
            drop(session);
            if let Ok(mut m) = s.sessions.lock() {
                m.remove(&id);
            }
            // Before the question, nobody has seen this connection, so its end isn't news.
            if asked {
                s.events.event(id, result.map_or_else(Event::Failed, |()| Event::Finished));
            }
        });
        if spawned.is_err() {
            this.waiting.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

struct Session<'a> {
    id: u64,
    shared: &'a Arc<Shared>,
    ctl: Arc<Control>,
    waiting: bool,
    asked: bool,
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        self.stop_waiting();
        if self.asked {
            self.shared.busy.store(false, Ordering::Release);
        }
    }
}

/// What the sending device said about itself.
struct Peer {
    info: Option<EndpointInfo>,
    /// The kinds of network it can join.
    mediums: Vec<i32>,
    direct_types: Vec<i32>,
    role: MediumRole,
}

struct Incoming {
    name: String,
    mime: String,
    size: u64,
    done: u64,
    sink: Option<Box<dyn Sink>>,
}

struct IncomingText {
    id: i64,
    size: u64,
    got: Vec<u8>,
    done: bool,
}

/// What is on offer: files or texts, never both.
#[derive(Default)]
struct Offer {
    files: Vec<FileMetadata>,
    texts: Vec<TextMetadata>,
}

impl Session<'_> {
    fn stop_waiting(&mut self) {
        if std::mem::take(&mut self.waiting) {
            self.shared.waiting.fetch_sub(1, Ordering::Relaxed);
        }
    }

    fn event(&self, e: Event) {
        self.shared.events.event(self.id, e);
    }

    fn debug(&self, step: &str) {
        self.shared.events.debug(self.id, step);
    }

    fn run(&mut self, mut link: Link) -> Result<()> {
        let deadline = Instant::now() + SETUP;
        let close = link.close.clone();
        let setup = (|| -> Result<_> {
            let request = read_frame(&mut *link.read, MAX_PLAIN_FRAME, deadline)?;
            let from = OfflineFrame::decode(request)
                .ok()
                .and_then(|f| f.v1)
                .filter(|v| v.frame_type == Some(frame::CONNECTION_REQUEST))
                .and_then(|v| v.connection_request)
                .ok_or(Error::Protocol("expected a connection request"))?;
            let info = from.endpoint_info.as_deref().and_then(EndpointInfo::parse);
            self.debug(&format!("connection request from {info:?}"));
            let id = from.endpoint_id.unwrap_or_default();
            let wifi = from.medium_metadata.unwrap_or_default();
            self.debug(&format!("its Wi-Fi: {wifi:?}"));
            let keys = ukey::server(&mut *link.read, &mut link.write, deadline)?;
            self.debug("keys exchanged");
            let own = &self.shared.profile;
            let conn = Conn::start(link, &keys, own.os, id, own.endpoint_id_str(), self.ctl.clone(), deadline)?;
            let role = wifi.role.unwrap_or_default();
            Ok((Peer { info, mediums: from.mediums, direct_types: wifi.direct_types, role }, keys.pin(), conn))
        })();
        let (peer, pin, mut conn) = setup.inspect_err(|_| close())?;
        let result = self.transfer(&mut conn, peer, pin, deadline);
        conn.end(result == Err(Error::Cancelled));
        result
    }

    fn transfer(&mut self, conn: &mut Conn, from: Peer, pin: String, deadline: Instant) -> Result<()> {
        self.debug("both sides accepted the connection");
        conn.paired_key(None)?;
        let offered = self.introduction(conn, deadline)?;
        self.stop_waiting();

        let mut files: HashMap<i64, Incoming> = HashMap::new();
        let mut list = Vec::new();
        let mut total = 0u64;
        for f in offered.files {
            let size = f.size.and_then(|s| u64::try_from(s).ok()).ok_or(Error::Protocol("bad file size"))?;
            let id = f.payload_id.ok_or(Error::Protocol("file without an id"))?;
            let name = clean_name(f.name.as_deref().unwrap_or(""));
            let mime = f.mime_type.unwrap_or_else(|| "application/octet-stream".into());
            total = total.saturating_add(size);
            list.push(FileInfo { name: name.clone(), size });
            conn.expect_file(id);
            if files.insert(id, Incoming { name, mime, size, done: 0, sink: None }).is_some() {
                return Err(Error::Protocol("two files with the same id"));
            }
        }

        // The texts, in the order they were announced.
        let mut texts: Vec<IncomingText> = Vec::new();
        let mut text: Option<TextInfo> = None;
        for t in offered.texts {
            let size = t.size.and_then(|s| u64::try_from(s).ok()).filter(|s| *s > 0).ok_or(Error::Protocol("bad text size"))?;
            let id = t.payload_id.ok_or(Error::Protocol("text without an id"))?;
            total = total.saturating_add(size);
            if total > MAX_TEXT_TOTAL || texts.iter().any(|t| t.id == id) {
                return Err(Error::Protocol("too much text, or two with the same id"));
            }
            conn.expect_file(id);
            texts.push(IncomingText { id, size, got: Vec::new(), done: false });
            let (link, title) = (t.text_type == Some(share::TEXT_LINK), t.title.unwrap_or_default());
            text = Some(match text {
                None => TextInfo { link, title: if link { link_title(&title) } else { clean_label(&title) }, size },
                Some(_) => TextInfo { link: false, title: format!("{} texts", texts.len()), size: total },
            });
        }

        let refuse = |conn: &mut Conn, status: i32, why: Error| {
            respond(conn, status)?;
            Err(why)
        };
        if self.shared.busy.swap(true, Ordering::Acquire) {
            return refuse(conn, share::STATUS_REJECT, Error::Busy);
        }
        self.asked = true;
        let info = from.info.unwrap_or(EndpointInfo { name: None, device: crate::DeviceType::Unknown, qr: None });
        let moves = crate::moves_to_wifi(total) && conn.is_slow();
        self.event(Event::Request { device: info.name, kind: info.device, code: pin, files: list, text, total, moves });
        if files.values().any(|f| f.size > MAX_FILE_BYTES) {
            return refuse(conn, share::STATUS_REJECT, Error::TooLarge);
        }
        // Leave some room for the rest of the system.
        if !files.is_empty() && self.shared.storage.free_space().is_some_and(|free| total.saturating_add(50 << 20) > free) {
            return refuse(conn, share::STATUS_NOT_ENOUGH_SPACE, Error::NotEnoughSpace);
        }

        let until = Instant::now() + ASK;
        let accepted = loop {
            if let Some(a) = self.ctl.answered() {
                break a;
            }
            if Instant::now() > until {
                return refuse(conn, share::STATUS_TIMED_OUT, Error::TimedOut);
            }
            if conn.poll(Duration::from_millis(100))?.is_some_and(|m| matches!(m, Msg::Chunk(_))) {
                return Err(Error::Protocol("files sent before they were accepted"));
            }
        };
        if !accepted {
            return refuse(conn, share::STATUS_REJECT, Error::Declined);
        }
        respond(conn, share::STATUS_ACCEPT)?;
        self.event(Event::Accepted);

        let mut meter = Meter::new(total);
        let mut patience = (total > BEARABLE && conn.is_slow()).then(|| Instant::now() + PATIENCE);
        if total > SMALL && conn.is_slow() {
            self.debug(&format!("the other device can join {:?} and make {:?}", from.mediums, from.role));
            if conn.find_network(total, &from.mediums, &from.direct_types, &from.role)? {
                self.debug("asked it to make a network");
                patience = patience.map(|p| p + REPLY);
            }
        }
        while !files.is_empty() || texts.iter().any(|t| !t.done) {
            if patience.is_some() && !conn.is_slow() {
                patience = None;
            }
            // Some devices start before the network is there, which is fine.
            let m = match patience {
                Some(until) if Instant::now() > until => return Err(Error::NoLink),
                Some(_) => conn.poll(Duration::from_millis(100))?,
                None => Some(conn.next(Instant::now() + Duration::from_secs(60))?),
            };
            if let Some(Msg::Chunk(c)) = m {
                if let Some(p) = meter.add(c.body.len()) {
                    self.event(p);
                }
                match texts.iter_mut().find(|t| t.id == c.id) {
                    Some(t) => t.add(&c)?,
                    None => self.save(&mut files, c)?,
                }
            }
        }
        self.event(meter.last());
        if !texts.is_empty() {
            let all: Vec<_> = texts.iter().map(|t| String::from_utf8_lossy(&t.got)).collect();
            self.event(Event::Text(all.join("\n")));
        }
        Ok(())
    }

    /// Waits for the list of files or texts.
    fn introduction(&self, conn: &mut Conn, deadline: Instant) -> Result<Offer> {
        let mut offer = Offer::default();
        loop {
            let Msg::Share(v1) = conn.next(deadline)? else {
                return Err(Error::Protocol("files sent before they were announced"));
            };
            self.debug(&format!("message type {:?}", v1.frame_type));
            match v1.frame_type {
                Some(share::PAIRED_KEY_ENCRYPTION) => conn.share(share::PAIRED_KEY_RESULT, |v| {
                    v.paired_key_result = Some(PairedKeyResult { status: Some(share::PAIRED_KEY_UNABLE) });
                })?,
                Some(share::INTRODUCTION) => {
                    let intro = v1.introduction.unwrap_or_default();
                    offer.files.extend(intro.files);
                    offer.texts.extend(intro.texts);
                    let (files, texts) = (offer.files.len(), offer.texts.len());
                    let others = intro.wifi.len() + intro.apps.len();
                    let nothing = files + texts == 0 && intro.expect_more != Some(true);
                    if others > 0 || files > MAX_FILES || texts > MAX_TEXTS || (files > 0 && texts > 0) || nothing {
                        respond(conn, share::STATUS_UNSUPPORTED)?;
                        return Err(Error::Unsupported);
                    }
                    if intro.expect_more != Some(true) {
                        return Ok(offer);
                    }
                }
                _ => {}
            }
        }
    }

    fn save(&self, files: &mut HashMap<i64, Incoming>, c: Chunk) -> Result<()> {
        let f = files.get_mut(&c.id).ok_or(Error::Protocol("a file that wasn't announced"))?;
        if u64::try_from(c.offset) != Ok(f.done) {
            return Err(Error::Protocol("file out of order"));
        }
        let done = f.done.saturating_add(c.body.len() as u64);
        if done > f.size {
            return Err(Error::Protocol("file longer than announced"));
        }
        let sink = match &mut f.sink {
            Some(s) => s,
            none => none.insert(self.shared.storage.create(&f.name, &f.mime).map_err(file_error)?),
        };
        sink.write_all(&c.body).map_err(file_error)?;
        f.done = done;
        if c.last {
            if f.done != f.size {
                return Err(Error::Protocol("file shorter than announced"));
            }
            if let Some(sink) = files.remove(&c.id).and_then(|f| f.sink.map(|s| (f.name, s))) {
                let place = sink.1.finish().map_err(file_error)?;
                self.event(Event::FileSaved { name: sink.0, place });
            }
        }
        Ok(())
    }
}

impl IncomingText {
    fn add(&mut self, c: &Chunk) -> Result<()> {
        if self.done || usize::try_from(c.offset) != Ok(self.got.len()) {
            return Err(Error::Protocol("text out of order"));
        }
        self.got.extend_from_slice(&c.body);
        let got = self.got.len() as u64;
        if got > self.size || (c.last && got != self.size) {
            return Err(Error::Protocol("text longer or shorter than announced"));
        }
        self.done = c.last;
        Ok(())
    }
}

fn respond(conn: &mut Conn, status: i32) -> Result<()> {
    conn.share(share::RESPONSE, |v| v.connection_response = Some(ShareResponse { status: Some(status) }))
}

fn file_error(e: io::Error) -> Error {
    match e.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Error::NotEnoughSpace,
        _ => Error::File,
    }
}
