//! Sending files or text to a device that was found on the network.

use crate::{
    conn::{chunk, Conn, Msg},
    endpoint::{random_id, Profile},
    error::{Error, Result},
    files::clean_name,
    network::{mediums, metadata, SMALL},
    proto::*,
    qr::QrKey,
    text::{TextInfo, MAX_TEXT_BYTES},
    ukey,
    wire::{write_frame, Link},
    Control, Event, Events, Meter, MAX_FILE_BYTES,
};
use bytes::Bytes;
use prost::Message;
use std::{
    fs::File,
    io::Read,
    net::{SocketAddr, TcpStream},
    path::Path,
    sync::{mpsc::sync_channel, Arc},
    thread,
    time::{Duration, Instant},
};

/// The size Android and Windows use themselves.
const CHUNK: usize = 64 * 1024;
/// Over Bluetooth, where a big one would hold up everything else.
const CHUNK_SLOW: usize = 8 * 1024;
const CONNECT: Duration = Duration::from_secs(4);
const SETUP: Duration = Duration::from_secs(20);
/// The person at the other end has to answer; phones stop asking after about a minute.
const ANSWER: Duration = Duration::from_secs(90);
/// Time for the other device to finish saving and hang up.
const GOODBYE: Duration = Duration::from_secs(15);

pub struct OutFile {
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub data: Box<dyn Read + Send>,
}

impl OutFile {
    pub fn open(path: &Path) -> Result<Self> {
        let f = File::open(path).map_err(|_| Error::File)?;
        let meta = f.metadata().map_err(|_| Error::File)?;
        if !meta.is_file() {
            return Err(Error::File);
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(Self { mime: mime_of(&name).into(), name, size: meta.len(), data: Box::new(f) })
    }
}

/// What goes in one transfer.
pub enum Content {
    Files(Vec<OutFile>),
    Text(String),
}

impl From<Vec<OutFile>> for Content {
    fn from(files: Vec<OutFile>) -> Self {
        Self::Files(files)
    }
}

impl From<String> for Content {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl Content {
    fn check(&self) -> Result<()> {
        match self {
            Self::Files(f) if f.is_empty() => Err(Error::File),
            Self::Files(f) if f.iter().any(|f| f.size > MAX_FILE_BYTES) => Err(Error::TooLarge),
            Self::Text(t) if t.is_empty() => Err(Error::File),
            Self::Text(t) if t.len() > MAX_TEXT_BYTES => Err(Error::TextTooLong),
            _ => Ok(()),
        }
    }

    fn total(&self) -> u64 {
        match self {
            Self::Files(f) => f.iter().map(|f| f.size).fold(0, u64::saturating_add),
            Self::Text(t) => t.len() as u64,
        }
    }
}

/// A transfer being sent. It carries on if this is dropped.
pub struct Sending {
    ctl: Arc<Control>,
}

impl Sending {
    pub fn cancel(&self) {
        self.ctl.cancel();
    }
}

/// Starts sending to the first address that answers. `to` finds the addresses, on the new thread
/// because that can take a while. `id` comes back with every event.
pub fn send(
    id: u64,
    to: impl FnOnce() -> Vec<SocketAddr> + Send + 'static,
    profile: Profile,
    content: impl Into<Content>,
    qr: Option<Arc<QrKey>>,
    events: Arc<dyn Events>,
) -> Result<Sending> {
    send_over(id, move || connect(&to()), profile, content, qr, events)
}

/// As `send`, over the connection that `open` makes, on the new thread.
pub(crate) fn send_over(
    id: u64,
    open: impl FnOnce() -> Result<Link> + Send + 'static,
    profile: Profile,
    content: impl Into<Content>,
    qr: Option<Arc<QrKey>>,
    events: Arc<dyn Events>,
) -> Result<Sending> {
    let content = content.into();
    content.check()?;
    let ctl = Arc::new(Control::default());
    let c = ctl.clone();
    thread::Builder::new()
        .name("quickshare-send".into())
        .spawn(move || {
            let result = open().and_then(|link| run(id, link, &profile, content, qr.as_deref(), &*events, &c));
            events.event(id, result.map_or_else(Event::Failed, |()| Event::Finished));
        })
        .map_err(|_| Error::Internal)?;
    Ok(Sending { ctl })
}

pub(crate) fn connect(to: &[SocketAddr]) -> Result<Link> {
    // IPv4 first: some networks don't pass IPv6 between devices.
    let (v4, v6): (Vec<_>, Vec<_>) = to.iter().partition(|a| a.is_ipv4());
    for addr in v4.into_iter().chain(v6) {
        if let Ok(s) = TcpStream::connect_timeout(&addr, CONNECT) {
            return Link::tcp(s).map_err(|_| Error::Unreachable);
        }
    }
    Err(Error::Unreachable)
}

fn run(
    id: u64,
    mut link: Link,
    profile: &Profile,
    content: Content,
    qr: Option<&QrKey>,
    events: &dyn Events,
    ctl: &Arc<Control>,
) -> Result<()> {
    let deadline = Instant::now() + SETUP;
    let close = link.close.clone();
    let total = content.total();
    let mediums = if link.bluetooth.is_some() { mediums(total, link.gatt) } else { vec![medium::WIFI_LAN] };
    let metadata = link.bluetooth.as_ref().map(|n| metadata(&**n));
    let setup = (|| -> Result<_> {
        let request = OfflineFrame::with(frame::CONNECTION_REQUEST, |v| {
            v.connection_request = Some(ConnectionRequest {
                endpoint_id: Some(profile.endpoint_id_str()),
                endpoint_name: Some(profile.name.clone()),
                mediums,
                endpoint_info: profile.endpoint_info().ok(),
                medium_metadata: metadata,
                keep_alive_interval_millis: Some(5_000),
                keep_alive_timeout_millis: Some(30_000),
            });
        });
        write_frame(&mut link.write, &request.encode_to_vec())?;
        let keys = ukey::client(&mut *link.read, &mut link.write, deadline)?;
        let conn = Conn::start(link, &keys, profile.os, profile.endpoint_id_str(), profile.endpoint_id_str(), ctl.clone(), deadline)?;
        Ok((keys, conn))
    })();
    let (keys, mut conn) = setup.inspect_err(|_| close())?;
    events.event(id, Event::Code(keys.pin()));

    let result = conn
        .paired_key(qr.map(|q| q.sign(&keys.auth)))
        .and_then(|()| transfer(id, &mut conn, content, events, deadline));
    match result {
        Ok(()) => conn.wait_for_goodbye(GOODBYE),
        Err(e) => {
            conn.end(e == Error::Cancelled);
            Err(e)
        }
    }
}

fn transfer(id: u64, conn: &mut Conn, content: Content, events: &dyn Events, deadline: Instant) -> Result<()> {
    // Both sides exchange and dismiss the paired keys before anything is announced.
    let (mut got_key, mut got_result) = (false, false);
    while !(got_key && got_result) {
        let Msg::Share(v1) = conn.next(deadline)? else { continue };
        match v1.frame_type {
            Some(share::PAIRED_KEY_ENCRYPTION) if !got_key => {
                got_key = true;
                conn.share(share::PAIRED_KEY_RESULT, |v| {
                    v.paired_key_result = Some(PairedKeyResult { status: Some(share::PAIRED_KEY_UNABLE) });
                })?;
            }
            Some(share::PAIRED_KEY_RESULT) => got_result = true,
            _ => {}
        }
    }

    match content {
        Content::Files(files) => send_files(id, conn, files, events),
        Content::Text(text) => send_text(id, conn, &text, events),
    }
}

/// Says what is coming, and waits for a yes.
fn ask(id: u64, conn: &mut Conn, what: Introduction, events: &dyn Events) -> Result<()> {
    conn.share(share::INTRODUCTION, |v| v.introduction = Some(what))?;
    let until = Instant::now() + ANSWER;
    let status = loop {
        if let Msg::Share(v1) = conn.next(until)? {
            if v1.frame_type == Some(share::RESPONSE) {
                break v1.connection_response.and_then(|r| r.status);
            }
        }
    };
    match status {
        Some(share::STATUS_ACCEPT) => {}
        Some(share::STATUS_NOT_ENOUGH_SPACE) => return Err(Error::NotEnoughSpace),
        Some(share::STATUS_UNSUPPORTED) => return Err(Error::Unsupported),
        Some(share::STATUS_TIMED_OUT) => return Err(Error::TimedOut),
        _ => return Err(Error::Declined),
    }
    events.event(id, Event::Accepted);
    Ok(())
}

fn chunk_size(conn: &Conn) -> usize {
    if conn.is_slow() { CHUNK_SLOW } else { CHUNK }
}

/// A text is a message of its own, announced like a file. `MAX_TEXT_BYTES` keeps it small.
fn send_text(id: u64, conn: &mut Conn, text: &str, events: &dyn Events) -> Result<()> {
    let info = TextInfo::of(text);
    let payload = random_id()?;
    let total = i64::try_from(text.len()).map_err(|_| Error::TextTooLong)?;
    let about = TextMetadata {
        title: Some(info.title),
        text_type: Some(if info.link { share::TEXT_LINK } else { share::TEXT_PLAIN }),
        payload_id: Some(payload),
        size: Some(total),
        id: Some(random_id()?),
    };
    ask(id, conn, Introduction { texts: vec![about], ..Default::default() }, events)?;

    let mut meter = Meter::new(info.size);
    let mut offset = 0i64;
    for block in text.as_bytes().chunks(chunk_size(conn)) {
        conn.send(&chunk(payload, PAYLOAD_BYTES, total, offset, 0, Some(Bytes::copy_from_slice(block))))?;
        offset = offset.saturating_add(block.len() as i64);
        conn.poll(Duration::ZERO)?;
        if let Some(p) = meter.add(block.len()) {
            events.event(id, p);
        }
    }
    conn.send(&chunk(payload, PAYLOAD_BYTES, total, total, LAST_CHUNK, None))?;
    events.event(id, meter.last());
    Ok(())
}

fn send_files(id: u64, conn: &mut Conn, files: Vec<OutFile>, events: &dyn Events) -> Result<()> {
    let files: Vec<(i64, OutFile)> =
        files.into_iter().map(|f| Ok((random_id()?, f))).collect::<Result<_>>()?;
    let list = files
        .iter()
        .map(|(payload, f)| {
            Ok(FileMetadata {
                name: Some(clean_name(&f.name)),
                file_type: Some(type_of(&f.mime, &f.name)),
                payload_id: Some(*payload),
                size: Some(i64::try_from(f.size).map_err(|_| Error::TooLarge)?),
                mime_type: Some(f.mime.clone()),
                id: Some(random_id()?),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    ask(id, conn, Introduction { files: list, ..Default::default() }, events)?;

    let total = files.iter().map(|(_, f)| f.size).fold(0, u64::saturating_add);
    if total > SMALL {
        conn.wait_for_network(total)?;
    }
    let mut meter = Meter::new(total);
    let size = chunk_size(conn);
    for (payload, f) in files {
        let total = i64::try_from(f.size).map_err(|_| Error::TooLarge)?;
        // Read ahead on another thread, so a slow disk and the network don't wait for each other.
        let (tx, rx) = sync_channel::<Result<Bytes>>(16);
        let (mut data, mut left) = (f.data, f.size);
        thread::Builder::new()
            .name("quickshare-file".into())
            .spawn(move || {
                while left > 0 {
                    let mut buf = vec![0u8; usize::try_from(left).unwrap_or(size).min(size)];
                    let block = match data.read_exact(&mut buf) {
                        Ok(()) => Ok(Bytes::from(buf)),
                        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Err(Error::FileChanged),
                        Err(_) => Err(Error::File),
                    };
                    left = left.saturating_sub(block.as_ref().map_or(left, |b| b.len() as u64));
                    if tx.send(block).is_err() {
                        return;
                    }
                }
            })
            .map_err(|_| Error::Internal)?;

        let mut offset = 0i64;
        for block in rx {
            let block = block?;
            let len = block.len();
            conn.send(&chunk(payload, PAYLOAD_FILE, total, offset, 0, Some(block)))?;
            offset = offset.saturating_add(len as i64);
            conn.poll(Duration::ZERO)?;
            if let Some(p) = meter.add(len) {
                events.event(id, p);
            }
        }
        if offset != total {
            return Err(Error::File);
        }
        conn.send(&chunk(payload, PAYLOAD_FILE, total, total, LAST_CHUNK, None))?;
    }
    events.event(id, meter.last());
    Ok(())
}

fn type_of(mime: &str, name: &str) -> i32 {
    match mime.split('/').next() {
        Some("image") => share::FILE_IMAGE,
        Some("video") => share::FILE_VIDEO,
        Some("audio") => share::FILE_AUDIO,
        _ if name.to_ascii_lowercase().ends_with(".apk") => share::FILE_ANDROID_APP,
        Some("text") => share::FILE_DOCUMENT,
        _ if mime == "application/pdf" || mime.contains("document") => share::FILE_DOCUMENT,
        _ => share::FILE_UNKNOWN,
    }
}

/// Enough for the other device to pick an icon and a viewer.
pub fn mime_of(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "pdf" => "application/pdf",
        "txt" | "log" | "md" => "text/plain",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "zip" => "application/zip",
        "apk" => "application/vnd.android.package-archive",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}
