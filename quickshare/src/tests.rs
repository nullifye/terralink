#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use crate::{
    conn::chunk,
    endpoint::*,
    proto::*,
    secure::Keys,
    wire::{read_frame, write_frame},
    *,
};
use prost::Message;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    path::PathBuf,
    sync::{mpsc, Arc, Mutex},
    thread,
};

// ---- helpers ----

struct Chan(Mutex<mpsc::Sender<Event>>);

impl Events for Chan {
    fn event(&self, _id: u64, event: Event) {
        let _ = self.0.lock().unwrap().send(event);
    }
}

fn chan() -> (Arc<Chan>, mpsc::Receiver<Event>) {
    let (tx, rx) = mpsc::channel();
    (Arc::new(Chan(Mutex::new(tx))), rx)
}

fn until(rx: &mpsc::Receiver<Event>, want: impl Fn(&Event) -> bool) -> Event {
    loop {
        let e = rx.recv_timeout(Duration::from_secs(30)).expect("expected another event");
        if want(&e) {
            return e;
        }
        assert!(!matches!(e, Event::Failed(_) | Event::Finished), "ended early: {e:?}");
    }
}

fn ended(rx: &mpsc::Receiver<Event>) -> Event {
    until(rx, |e| matches!(e, Event::Failed(_) | Event::Finished))
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!("quickshare-test-{:x}", random_id().unwrap()));
        fs::create_dir(&p).unwrap();
        Self(p)
    }

    fn names(&self) -> Vec<String> {
        let mut v: Vec<String> =
            fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn profile(name: &str) -> Profile {
    Profile::new(name, DeviceType::Laptop, Os::Apple).unwrap()
}

fn out(name: &str, data: Vec<u8>) -> OutFile {
    OutFile { name: name.into(), mime: mime_of(name).into(), size: data.len() as u64, data: Box::new(io::Cursor::new(data)) }
}

impl From<OutFile> for Content {
    fn from(file: OutFile) -> Self {
        Self::Files(vec![file])
    }
}

fn receiver(dir: &TempDir) -> (Receiver, SocketAddr, mpsc::Receiver<Event>) {
    receiver_with(Arc::new(Folder::new(&dir.0)))
}

fn receiver_with(storage: Arc<dyn Storage>) -> (Receiver, SocketAddr, mpsc::Receiver<Event>) {
    let (ev, rx) = chan();
    let r = Receiver::start(profile("Receiver"), storage, ev).unwrap();
    let addr = SocketAddr::from(([127, 0, 0, 1], r.port()));
    (r, addr, rx)
}

fn send_to(addr: SocketAddr, files: impl Into<Content>) -> (Sending, mpsc::Receiver<Event>) {
    let (ev, rx) = chan();
    (send(1, move || vec![addr], profile("Sender"), files, None, ev).unwrap(), rx)
}

fn is_request(e: &Event) -> bool {
    matches!(e, Event::Request { .. })
}

// ---- reference values, calculated separately with Python's hmac and hashlib ----

fn keys(auth: [u8; 32], next: [u8; 32], server: bool) -> Keys {
    Keys { auth, next, server }
}

fn counting<const N: usize>(f: impl Fn(usize) -> usize) -> [u8; N] {
    std::array::from_fn(|i| f(i) as u8)
}

#[test]
fn code_matches_reference() {
    assert_eq!(keys(counting(|i| i), [0; 32], true).pin(), "5095");
    assert_eq!(keys(counting(|i| i * 37 + 200), [0; 32], true).pin(), "3408");
    assert_eq!(keys([0xFF; 32], [0; 32], true).pin(), "6509");
    assert_eq!(keys([0; 32], [0; 32], true).pin(), "0000");
}

#[test]
fn qr_keys_match_reference() {
    let mut data = vec![0, 0, 2];
    data.extend(1..=32u8);
    let (token, name) = crate::qr::tokens_for_test(&data).unwrap();
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(hex(&token), "0437d95175045e8ce8dc777e93b6c358");
    assert_eq!(hex(&name), "39cfade1d68ccfdfe2b882e84d4e3860");
}

#[test]
fn service_name_matches_reference() {
    let p = Profile { endpoint_id: *b"ab12", ..profile("x") };
    assert_eq!(p.service_name(), "I2FiMTL8n14AAA");
    assert_eq!(endpoint_id_of("I2FiMTL8n14AAA").as_deref(), Some("ab12"));
    assert_eq!(endpoint_id_of("I2FiMTL8n14AAA==").as_deref(), Some("ab12"));
    assert_eq!(endpoint_id_of("printer"), None);
}

// ---- names ----

#[test]
fn endpoint_info_round_trip() {
    let p = profile("Raf’s phone");
    let info = EndpointInfo::parse_txt(&p.txt().unwrap()).unwrap();
    assert_eq!(info, EndpointInfo { name: Some("Raf’s phone".into()), device: DeviceType::Laptop, qr: None });
    // A long name is cut between characters, and still fits.
    let p = profile(&"é".repeat(500));
    let name = EndpointInfo::parse(&p.endpoint_info().unwrap()).unwrap().name.unwrap();
    assert!(name.len() <= 120 && name.chars().all(|c| c == 'é'));
}

#[test]
fn file_names_are_made_safe() {
    for (from, to) in [
        ("photo.jpg", "photo.jpg"),
        ("../../etc/passwd", "passwd"),
        ("..\\..\\x.exe", "x.exe"),
        ("/abs/олимп.txt", "олимп.txt"),
        ("..", "file"),
        ("", "file"),
        (".bashrc", "bashrc"),
        ("a:b*c?.txt", "a_b_c_.txt"),
        ("evil\u{202E}gpj.exe", "evilgpj.exe"),
        ("line\nbreak\0.txt", "linebreak.txt"),
        ("CON", "_CON"),
        ("con.txt", "_con.txt"),
        ("LPT1.tar.gz", "_LPT1.tar.gz"),
        ("console.log", "console.log"),
        ("trailing. . ", "trailing"),
    ] {
        assert_eq!(clean_name(from), to, "{from:?}");
    }
    let long = clean_name(&format!("{}.jpg", "ü".repeat(400)));
    assert!(long.len() <= 220 && long.ends_with(".jpg"));
}

#[test]
fn qr_recognises_the_device_that_scanned_it() {
    use aes_gcm::{aead::{Aead, KeyInit, Payload}, Aes128Gcm};
    let q = QrKey::new().unwrap();
    let data = base64::Engine::decode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        q.url().split_once("#key=").unwrap().1,
    )
    .unwrap();
    assert_eq!(data.len(), 35);
    let (token, key) = crate::qr::tokens_for_test(&data).unwrap();
    let info = |name: Option<&str>, qr: Vec<u8>| EndpointInfo {
        name: name.map(Into::into),
        device: DeviceType::Phone,
        qr: Some(qr),
    };
    assert_eq!(q.matches(&info(Some("Pixel"), token.to_vec())).as_deref(), Some("Pixel"));
    // A hidden phone sends its name encrypted.
    let sealed = Aes128Gcm::new(&key.into())
        .encrypt(&[7u8; 12].into(), Payload { msg: b"Hidden", aad: &token })
        .unwrap();
    let blob = [vec![7u8; 12], sealed].concat();
    assert_eq!(q.matches(&info(None, blob.clone())).as_deref(), Some("Hidden"));
    assert_eq!(QrKey::new().unwrap().matches(&info(None, blob)), None);
    assert!(qr_squares(&q.url()).unwrap().len() > 20);
}

// ---- encryption ----

#[test]
fn encrypted_messages_resist_tampering() {
    let (mut seal, _) = keys([1; 32], [2; 32], false).split().unwrap();
    let opener = || keys([1; 32], [2; 32], true).split().unwrap().1;
    let f = OfflineFrame::with(frame::KEEP_ALIVE, |_| {});
    let (one, two) = (seal.seal(&f).unwrap(), seal.seal(&f).unwrap());

    let mut o = opener();
    assert_eq!(o.open(one.clone().into()).unwrap(), f);
    assert_eq!(o.open(one.clone().into()), Err(Error::Protocol("wrong sequence number")), "repeated");
    assert_eq!(opener().open(two.into()), Err(Error::Protocol("wrong sequence number")), "skipped");
    // The server's own messages can't be sent back to it.
    let (mut own, _) = keys([1; 32], [2; 32], true).split().unwrap();
    assert!(opener().open(own.seal(&f).unwrap().into()).is_err());
    for i in 0..one.len() {
        let mut bad = one.clone();
        bad[i] ^= 1;
        assert!(opener().open(bad.into()).is_err(), "byte {i}");
        assert!(opener().open(one[..i].to_vec().into()).is_err(), "cut at {i}");
    }
}

// ---- whole transfers ----

#[test]
fn sends_and_receives() {
    let dir = TempDir::new();
    fs::write(dir.0.join("a.txt"), "already here").unwrap();
    let (r, addr, rx) = receiver(&dir);
    let big: Vec<u8> = (0..5_000_000u32).map(|i| (i * 7 / 3) as u8).collect();
    let (_s, tx) = send_to(addr, vec![out("a.txt", b"hello".to_vec()), out("empty.bin", vec![]), out("big.bin", big.clone())]);

    let Event::Request { device, kind, code, files, text: None, total, moves } = until(&rx, is_request) else { panic!() };
    assert!(!moves, "they share a network");
    assert_eq!((device.as_deref(), kind, total), (Some("Sender"), DeviceType::Laptop, 5_000_005));
    assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["a.txt", "empty.bin", "big.bin"]);
    assert_eq!(until(&tx, |e| matches!(e, Event::Code(_))), Event::Code(code), "both sides show the same code");
    assert_eq!(dir.names(), ["a.txt"], "nothing is written before the answer");

    r.answer(1, true);
    assert_eq!(ended(&tx), Event::Finished);
    assert_eq!(ended(&rx), Event::Finished);
    assert_eq!(dir.names(), ["a (1).txt", "a.txt", "big.bin", "empty.bin"]);
    assert_eq!(fs::read(dir.0.join("a.txt")).unwrap(), b"already here");
    assert_eq!(fs::read(dir.0.join("a (1).txt")).unwrap(), b"hello");
    assert!(fs::read(dir.0.join("big.bin")).unwrap() == big);

    // And again: the receiver is free for the next one.
    let (_s, tx) = send_to(addr, vec![out("b.txt", b"x".to_vec())]);
    until(&rx, is_request);
    r.answer(2, true);
    assert_eq!(ended(&tx), Event::Finished);
}

#[test]
fn receives_over_ipv6_too() {
    if std::net::TcpListener::bind("[::1]:0").is_err() {
        return; // not on this computer
    }
    let dir = TempDir::new();
    let (r, addr, rx) = receiver(&dir);
    let (_s, tx) = send_to(SocketAddr::new(std::net::Ipv6Addr::LOCALHOST.into(), addr.port()), vec![out("a.txt", vec![1])]);
    until(&rx, is_request);
    r.answer(1, true);
    assert_eq!(ended(&tx), Event::Finished);
    assert_eq!(dir.names(), ["a.txt"]);
}

#[test]
fn declining_writes_nothing() {
    let dir = TempDir::new();
    let (r, addr, rx) = receiver(&dir);
    let (_s, tx) = send_to(addr, vec![out("a.txt", vec![1])]);
    until(&rx, is_request);
    r.answer(1, false);
    assert_eq!(ended(&tx), Event::Failed(Error::Declined));
    assert_eq!(ended(&rx), Event::Failed(Error::Declined));
    assert!(dir.names().is_empty());
}

/// Endless data, so a transfer is certain to be running when it is cancelled.
fn endless() -> OutFile {
    OutFile { name: "big".into(), mime: String::new(), size: 2 << 30, data: Box::new(io::repeat(5)) }
}

#[test]
fn cancelling_from_either_side_leaves_nothing() {
    for by_sender in [true, false] {
        let dir = TempDir::new();
        let (r, addr, rx) = receiver(&dir);
        let (s, tx) = send_to(addr, vec![endless()]);
        until(&rx, is_request);
        r.answer(1, true);
        until(&rx, |e| matches!(e, Event::Progress { .. }));
        assert_eq!(dir.names(), ["big.part"], "an unfinished file never looks finished");
        let (here, there) = (Event::Failed(Error::Cancelled), Event::Failed(Error::PeerCancelled));
        if by_sender {
            s.cancel();
            assert_eq!((ended(&tx), ended(&rx)), (here, there));
        } else {
            r.cancel(1);
            assert_eq!((ended(&rx), ended(&tx)), (here, there));
        }
        assert!(dir.names().is_empty());
    }
}

#[test]
fn cancelling_before_the_answer_closes_the_question() {
    let dir = TempDir::new();
    let (_r, addr, rx) = receiver(&dir);
    let (s, tx) = send_to(addr, vec![out("a.txt", vec![1])]);
    until(&rx, is_request);
    s.cancel();
    assert_eq!(ended(&tx), Event::Failed(Error::Cancelled));
    assert_eq!(ended(&rx), Event::Failed(Error::PeerCancelled));
}

#[test]
fn switching_off_ends_a_transfer() {
    let dir = TempDir::new();
    let (r, addr, rx) = receiver(&dir);
    let (_s, tx) = send_to(addr, vec![endless()]);
    until(&rx, is_request);
    r.answer(1, true);
    until(&rx, |e| matches!(e, Event::Progress { .. }));
    drop(r);
    assert_eq!(ended(&rx), Event::Failed(Error::Cancelled));
    assert!(matches!(ended(&tx), Event::Failed(_)));
    assert!(dir.names().is_empty());
    thread::sleep(Duration::from_millis(400));
    assert!(TcpStream::connect(addr).is_err(), "no longer listening");
}

#[test]
fn only_one_question_at_a_time() {
    let dir = TempDir::new();
    let (r, addr, rx) = receiver(&dir);
    let (_a, atx) = send_to(addr, vec![out("a.txt", vec![1])]);
    until(&rx, is_request);
    let (_b, btx) = send_to(addr, vec![out("b.txt", vec![2])]);
    assert_eq!(ended(&btx), Event::Failed(Error::Declined));
    r.answer(1, true);
    assert_eq!(ended(&atx), Event::Finished);
    assert_eq!(dir.names(), ["a.txt"]);
}

#[test]
fn hub_runs_one_transfer_at_a_time() {
    struct Ids(Mutex<mpsc::Sender<(u64, Event)>>);
    impl Events for Ids {
        fn event(&self, id: u64, event: Event) {
            let _ = self.0.lock().unwrap().send((id, event));
        }
    }
    let hub = || {
        let (tx, rx) = mpsc::channel();
        (Hub::new(DeviceType::Laptop, Os::Apple, Arc::new(Ids(Mutex::new(tx)))), rx)
    };
    let wait = |rx: &mpsc::Receiver<(u64, Event)>, want: fn(&Event) -> bool| loop {
        let (id, e) = rx.recv_timeout(Duration::from_secs(30)).unwrap();
        if want(&e) {
            return (id, e);
        }
    };
    let over = |e: &Event| matches!(e, Event::Finished | Event::Failed(_));
    let dir = TempDir::new();
    let ((a, ax), (b, bx)) = (hub(), hub());
    let on = |h: &Hub| h.start_receiving("Mac", Arc::new(Folder::new(&dir.0))).unwrap();
    let (at_a, at_b) = (on(&a), on(&b));
    let to = |at: &Announcement| vec![format!("localhost:{}", at.port)];

    // Each sees the other, but not itself, and only a code that was scanned counts.
    assert!(a.nearby(&at_a.service_name, &at_a.txt).is_none());
    let seen = a.nearby(&at_b.service_name, &at_b.txt).unwrap();
    assert_eq!((seen.name.as_str(), seen.scanned), ("Mac", false));

    let sent = a.send("A", to(&at_b), None, vec![endless()], false).unwrap();
    let (asked, _) = wait(&bx, is_request);
    assert!(is_sending(sent) && !is_sending(asked));
    assert_eq!(a.send("A", to(&at_b), None, vec![out("x", vec![1])], false), Err(Error::Busy));
    assert_eq!(b.send("B", to(&at_a), None, vec![out("x", vec![1])], false), Err(Error::Busy), "a question is open");
    b.answer(asked, true);
    wait(&bx, |e| matches!(e, Event::Progress { .. }));
    // Someone else who asks the sending device is turned away without a question.
    let (_s, tx) = send_to(SocketAddr::from(([127, 0, 0, 1], at_a.port)), vec![out("y", vec![1])]);
    assert_eq!(ended(&tx), Event::Failed(Error::Declined));
    a.cancel(sent);
    assert_eq!(wait(&ax, over), (sent, Event::Failed(Error::Cancelled)));
    assert_eq!(wait(&bx, over), (asked, Event::Failed(Error::PeerCancelled)));

    // Free again at once, the other way round, and with new ids after a restart.
    let at_a = on(&a);
    b.send("B", to(&at_a), None, vec![out("x", vec![1])], false).unwrap();
    let (again, _) = wait(&ax, is_request);
    assert!(again > sent);
    a.answer(again, true);
    assert_eq!(wait(&bx, over).1, Event::Finished);
    assert_eq!(dir.names(), ["x"]);

    // Quitting halfway leaves nothing unfinished behind.
    let at_a = on(&a);
    b.send("B", to(&at_a), None, vec![endless()], false).unwrap();
    a.answer(wait(&ax, is_request).0, true);
    wait(&ax, |e| matches!(e, Event::Progress { .. }));
    a.shut_down();
    assert_eq!(dir.names(), ["x"]);
}

#[test]
fn size_limits() {
    let over = || OutFile { size: MAX_FILE_BYTES + 1, ..out("big", vec![]) };
    let (ev, _rx) = chan();
    let addr = SocketAddr::from(([127, 0, 0, 1], 9));
    assert!(matches!(send(1, move || vec![addr], profile("x"), vec![over()], None, ev), Err(Error::TooLarge)));
    let (_s, tx) = send_to(addr, vec![out("a", vec![1])]);
    assert_eq!(ended(&tx), Event::Failed(Error::Unreachable));
}

/// A disk with a set amount of room that keeps only a checksum.
struct FakeDisk {
    room: u64,
    claims: Option<u64>,
    sum: Arc<Mutex<Vec<String>>>,
}

struct FakeFile {
    room: u64,
    hash: Sha256,
    sum: Arc<Mutex<Vec<String>>>,
}

impl Storage for FakeDisk {
    fn free_space(&self) -> Option<u64> {
        self.claims
    }

    fn create(&self, _: &str, _: &str) -> io::Result<Box<dyn Sink>> {
        Ok(Box::new(FakeFile { room: self.room, hash: Sha256::new(), sum: self.sum.clone() }))
    }
}

impl Write for FakeFile {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.room = self.room.checked_sub(b.len() as u64).ok_or(io::ErrorKind::StorageFull)?;
        self.hash.update(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Sink for FakeFile {
    fn finish(self: Box<Self>) -> io::Result<String> {
        self.sum.lock().unwrap().push(format!("{:?}", self.hash.finalize()));
        Ok("memory".into())
    }
}

#[test]
fn full_disk() {
    // Known in advance: the sender is told why.
    let (_r, addr, rx) =
        receiver_with(Arc::new(FakeDisk { room: 0, claims: Some(1000), sum: Arc::default() }));
    let (_s, tx) = send_to(addr, vec![out("a", vec![1; 5000])]);
    assert_eq!(ended(&tx), Event::Failed(Error::NotEnoughSpace));
    assert_eq!(ended(&rx), Event::Failed(Error::NotEnoughSpace));
    // Found out halfway.
    let (r, addr, rx) = receiver_with(Arc::new(FakeDisk { room: 1 << 20, claims: None, sum: Arc::default() }));
    let (_s, tx) = send_to(addr, vec![endless()]);
    until(&rx, is_request);
    r.answer(1, true);
    assert_eq!(ended(&rx), Event::Failed(Error::NotEnoughSpace));
    assert!(matches!(ended(&tx), Event::Failed(_)));
}

#[test]
fn a_file_that_shrinks_while_sending_fails() {
    let dir = TempDir::new();
    let (r, addr, rx) = receiver(&dir);
    let (_s, tx) = send_to(addr, vec![OutFile { size: 1_000_000, ..out("a", vec![1; 500_000]) }]);
    until(&rx, is_request);
    r.answer(1, true);
    assert_eq!(ended(&tx), Event::Failed(Error::FileChanged));
    assert!(matches!(ended(&rx), Event::Failed(_)));
    assert!(dir.names().is_empty());
}

/// Past 2 GB, where 32-bit sizes break. Slow without --release, so run on request:
/// cargo test --release -- --ignored --nocapture
#[test]
#[ignore]
fn three_gigabytes_with_speed() {
    let size = 3u64 << 30;
    let sum = Arc::new(Mutex::new(Vec::new()));
    let (r, addr, rx) = receiver_with(Arc::new(FakeDisk { room: size, claims: None, sum: sum.clone() }));
    struct Counting(u64);
    impl Read for Counting {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            for w in b.chunks_mut(8) {
                let n = w.len();
                w.copy_from_slice(&self.0.to_le_bytes()[..n]);
                self.0 += 1;
            }
            Ok(b.len())
        }
    }
    let (_s, tx) = send_to(addr, vec![OutFile { name: "b".into(), mime: String::new(), size, data: Box::new(Counting(0)) }]);
    until(&rx, is_request);
    r.answer(1, true);
    until(&rx, |e| *e == Event::Accepted);
    let t = std::time::Instant::now();
    assert_eq!(ended(&tx), Event::Finished);
    assert_eq!(ended(&rx), Event::Finished);
    println!("{:.0} MB/s through both ends on this computer", size as f64 / 1e6 / t.elapsed().as_secs_f64());
    let (mut c, mut h, mut left, mut buf) = (Counting(0), Sha256::new(), size, vec![0u8; 1 << 16]);
    while left > 0 {
        c.read_exact(&mut buf).unwrap();
        h.update(&buf);
        left -= buf.len() as u64;
    }
    assert_eq!(*sum.lock().unwrap(), [format!("{:?}", h.finalize())]);
}

// ---- a hostile sender ----

/// Connects like a sender and gets through the key exchange, to misbehave afterwards.
struct Rogue {
    link: Link,
    seal: crate::secure::Sealer,
}

impl Rogue {
    fn connect(addr: SocketAddr) -> Self {
        // Refused while too many others are waiting, which is how it should be.
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            match Self::try_connect(addr) {
                Ok(r) => return r,
                Err(e) => assert!(Instant::now() < until, "{e:?}"),
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn try_connect(addr: SocketAddr) -> Result<Self> {
        let mut link = Link::tcp(TcpStream::connect(addr)?)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let req = OfflineFrame::with(frame::CONNECTION_REQUEST, |v| {
            v.connection_request = Some(ConnectionRequest::default());
        });
        write_frame(&mut link.write, &req.encode_to_vec())?;
        let keys = crate::ukey::client(&mut *link.read, &mut link.write, deadline)?;
        let ok = OfflineFrame::with(frame::CONNECTION_RESPONSE, |v| {
            v.connection_response = Some(ConnectionResponse { response: Some(RESPONSE_ACCEPT), ..Default::default() });
        });
        write_frame(&mut link.write, &ok.encode_to_vec())?;
        Ok(Self { link, seal: keys.split()?.0 })
    }

    fn frame(&mut self, f: &OfflineFrame) {
        let data = self.seal.seal(f).unwrap();
        // The receiver may have hung up already, which is the point.
        let _ = write_frame(&mut self.link.write, &data);
    }

    fn share(&mut self, f: &ShareFrame) {
        let b = f.encode_to_vec();
        self.frame(&chunk(random_id().unwrap(), PAYLOAD_BYTES, b.len() as i64, 0, 1, Some(b.into())));
    }

    fn offer(&mut self, texts: Vec<TextMetadata>) {
        self.share(&ShareFrame::with(share::INTRODUCTION, |v| {
            v.introduction = Some(Introduction { texts, ..Default::default() });
        }));
    }

    fn text(id: i64, size: i64) -> TextMetadata {
        TextMetadata { title: Some("Hi \u{202E}there\n".into()), payload_id: Some(id), size: Some(size), ..Default::default() }
    }

    fn introduce(&mut self, files: Vec<FileMetadata>) {
        self.share(&ShareFrame::with(share::INTRODUCTION, |v| {
            v.introduction = Some(Introduction { files, ..Default::default() });
        }));
    }

    fn file(id: i64, name: &str, size: i64) -> FileMetadata {
        FileMetadata { name: Some(name.into()), payload_id: Some(id), size: Some(size), ..Default::default() }
    }

    fn closed(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match read_frame(&mut *self.link.read, 1 << 20, deadline) {
                Ok(_) => {}
                Err(e) => {
                    assert!(Instant::now() < deadline, "still connected");
                    assert_eq!(e, Error::Lost);
                    return;
                }
            }
        }
    }
}

#[test]
fn rogue_file_offers() {
    let dir = TempDir::new();
    let (r, addr, rx) = receiver(&dir);
    // Refused without bothering anyone.
    for files in [
        vec![],
        vec![Rogue::file(1, "a", -1)],
        vec![Rogue::file(1, "a", 1), Rogue::file(1, "b", 1)],
        vec![FileMetadata::default()],
    ] {
        let mut x = Rogue::connect(addr);
        x.introduce(files);
        x.closed();
    }
    assert!(rx.try_recv().is_err(), "no question was asked");
    // Files before a yes.
    let mut x = Rogue::connect(addr);
    x.introduce(vec![Rogue::file(1, "../../evil", 3)]);
    let Event::Request { files, .. } = until(&rx, is_request) else { panic!() };
    assert_eq!(files[0].name, "evil");
    x.frame(&chunk(1, PAYLOAD_FILE, 3, 0, 1, Some(vec![1, 2, 3].into())));
    assert!(matches!(ended(&rx), Event::Failed(Error::Protocol(_))));
    // Over the limit: asked, so the person learns why, and refused at once.
    let mut x = Rogue::connect(addr);
    x.introduce(vec![Rogue::file(1, "huge", MAX_FILE_BYTES as i64 + 1)]);
    assert_eq!({ until(&rx, is_request); ended(&rx) }, Event::Failed(Error::TooLarge));

    // After a yes: more than announced, at the wrong place, too little, or another file.
    let mut id = 6;
    for (file, offset, flags, body) in [(1, 0, 0, vec![0; 4]), (1, 1, 0, vec![0]), (1, 0, 1, vec![0]), (2, 0, 0, vec![0])] {
        id += 1;
        let mut x = Rogue::connect(addr);
        x.introduce(vec![Rogue::file(1, "a", 3)]);
        until(&rx, is_request);
        r.answer(id, true);
        until(&rx, |e| *e == Event::Accepted);
        x.frame(&chunk(file, PAYLOAD_FILE, 3, offset, flags, Some(body.into())));
        assert!(matches!(ended(&rx), Event::Failed(Error::Protocol(_))));
    }
    assert!(dir.names().is_empty());
}

#[test]
fn wifi_passwords_apps_and_mixtures_are_refused() {
    let dir = TempDir::new();
    let (_r, addr, rx) = receiver(&dir);
    for offer in [
        Introduction { wifi: vec![OtherMetadata {}], ..Default::default() },
        Introduction { apps: vec![OtherMetadata {}], ..Default::default() },
        Introduction { texts: vec![Rogue::text(1, 1)], files: vec![Rogue::file(2, "a", 1)], ..Default::default() },
        Introduction { texts: (1..=11).map(|i| Rogue::text(i, 1)).collect(), ..Default::default() },
    ] {
        let mut x = Rogue::connect(addr);
        x.share(&ShareFrame::with(share::INTRODUCTION, |v| v.introduction = Some(offer)));
        x.closed();
    }
    assert!(rx.try_recv().is_err());
}

#[test]
fn text_info_tells_links_from_text_and_gives_nothing_away() {
    let of = |t: &str| {
        let i = TextInfo::of(t);
        (i.link, i.title)
    };
    for (text, site) in [
        ("https://github.com/nullifye/terralink", "github.com"),
        (" HTTP://Example.com:8080?q=secret \n", "example.com"),
        ("https://google.com@evil.example/login", "evil.example"),
        ("https://evil.example\\@google.com", "evil.example"),
        ("http://192.168.0.7/x", "192.168.0.7"),
    ] {
        assert_eq!(of(text), (true, site.into()), "{text}");
    }
    for text in [
        "hunter2", "see https://example.com", "https://", "https:///x", "javascript://x/%0aalert(1)", "file:///etc/passwd",
        "https://example.com\nhttps://example.org", "https://exa\u{202E}mple.com", "example.com",
    ] {
        let (link, title) = of(text);
        assert!(!link && title == format!("{} characters", text.chars().count()), "{text}: {title}");
    }
    // As phones announce it: cut, with the mark for that.
    assert_eq!(crate::text::link_title("https://www.example.com/share/1…"), "www.example.com");
    assert_eq!(crate::text::link_title("A page"), "A page");
    assert_eq!(of("é"), (false, "1 character".into()));
    assert_eq!(TextInfo::of("é").size, 2);
}

#[test]
fn text_arrives_exactly_and_is_not_saved() {
    let dir = TempDir::new();
    let (r, addr, rx) = receiver(&dir);
    let long = "Apa khabar? السلام عليكم 👩‍👩‍👧\r\n\t".repeat(1700);
    assert!(long.len() > 64 * 1024 && long.len() <= MAX_TEXT_BYTES);
    for (i, text) in ["hunter2", "https://example.com/a?b=c", "\u{feff} tab\tand\0nul ", &long].into_iter().enumerate() {
        let (_s, tx) = send_to(addr, text.to_string());
        let asked = until(&rx, is_request);
        assert!(!format!("{asked:?}").contains(text), "the question gives the text away");
        let Event::Request { files, text: Some(info), total, code, .. } = asked else { panic!() };
        assert_eq!((files.len(), total, &info), (0, text.len() as u64, &TextInfo::of(text)));
        assert_eq!(until(&tx, |e| matches!(e, Event::Code(_))), Event::Code(code));
        r.answer(i as u64 + 1, true);
        assert_eq!(until(&rx, |e| matches!(e, Event::Text(_))), Event::Text(text.into()));
        assert_eq!((ended(&rx), ended(&tx)), (Event::Finished, Event::Finished));
    }
    assert!(dir.names().is_empty());
}

#[test]
fn declined_or_cancelled_text_is_not_shown() {
    let dir = TempDir::new();
    let (r, addr, rx) = receiver(&dir);
    let (_s, tx) = send_to(addr, "secret".to_string());
    until(&rx, is_request);
    r.answer(1, false);
    // Nothing but the end may follow.
    assert_eq!(rx.recv_timeout(Duration::from_secs(30)).unwrap(), Event::Failed(Error::Declined));
    assert_eq!(ended(&tx), Event::Failed(Error::Declined));
    let (s, tx) = send_to(addr, "secret".to_string());
    until(&rx, is_request);
    s.cancel();
    assert_eq!(rx.recv_timeout(Duration::from_secs(30)).unwrap(), Event::Failed(Error::PeerCancelled));
    assert_eq!(ended(&tx), Event::Failed(Error::Cancelled));
}

#[test]
fn text_limits() {
    let addr = SocketAddr::from(([127, 0, 0, 1], 9));
    let try_it = |t: String| send(1, move || vec![addr], profile("x"), t, None, chan().0).err();
    assert_eq!(try_it("a".repeat(MAX_TEXT_BYTES + 1)), Some(Error::TextTooLong));
    assert_eq!(try_it(String::new()), Some(Error::File));
    assert!(!moves_to_wifi(MAX_TEXT_BYTES as u64));
}

#[test]
fn rogue_text_offers() {
    let dir = TempDir::new();
    let (r, addr, rx) = receiver(&dir);
    // Refused without bothering anyone.
    for texts in [
        vec![TextMetadata::default()],
        vec![Rogue::text(1, 0)],
        vec![Rogue::text(1, -1)],
        vec![Rogue::text(1, 1), Rogue::text(1, 1)],
        vec![Rogue::text(1, 600_000), Rogue::text(2, 600_000)],
    ] {
        let mut x = Rogue::connect(addr);
        x.offer(texts);
        x.closed();
    }
    assert!(rx.try_recv().is_err(), "no question was asked");
    // Text before a yes.
    let mut x = Rogue::connect(addr);
    x.offer(vec![Rogue::text(1, 3)]);
    let Event::Request { text: Some(info), .. } = until(&rx, is_request) else { panic!() };
    assert_eq!(info, TextInfo { link: false, title: "Hi there".into(), size: 3 });
    x.frame(&chunk(1, PAYLOAD_BYTES, 3, 0, 1, Some(vec![b'a'; 3].into())));
    assert!(matches!(ended(&rx), Event::Failed(Error::Protocol(_))));

    // After a yes: more than announced, at the wrong place, too little, or another text.
    let mut id = 6;
    for (text, offset, flags, body) in [(1, 0, 0, vec![b'a'; 4]), (1, 1, 0, vec![b'a']), (1, 0, 1, vec![b'a']), (2, 0, 1, vec![b'a'])] {
        id += 1;
        let mut x = Rogue::connect(addr);
        x.offer(vec![Rogue::text(1, 3)]);
        until(&rx, is_request);
        r.answer(id, true);
        until(&rx, |e| *e == Event::Accepted);
        x.frame(&chunk(text, PAYLOAD_BYTES, 3, offset, flags, Some(body.into())));
        assert!(matches!(rx.recv_timeout(Duration::from_secs(30)).unwrap(), Event::Failed(Error::Protocol(_))));
    }

    // Two at once, the last one first, and one of them isn't proper text.
    let mut x = Rogue::connect(addr);
    x.offer(vec![Rogue::text(1, 2), Rogue::text(2, 1)]);
    let Event::Request { text: Some(info), .. } = until(&rx, is_request) else { panic!() };
    assert_eq!((info.title.as_str(), info.size), ("2 texts", 3));
    r.answer(id + 1, true);
    until(&rx, |e| *e == Event::Accepted);
    x.frame(&chunk(2, PAYLOAD_BYTES, 1, 0, 1, Some(vec![0xff].into())));
    x.frame(&chunk(1, PAYLOAD_BYTES, 2, 0, 0, Some(b"ok".to_vec().into())));
    x.frame(&chunk(1, PAYLOAD_BYTES, 2, 2, 1, None));
    assert_eq!(until(&rx, |e| matches!(e, Event::Text(_))), Event::Text("ok\n\u{fffd}".into()));
    assert_eq!(ended(&rx), Event::Finished);
    assert!(dir.names().is_empty());
}

/// A small repeatable random generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn bytes(&mut self, max: usize) -> Vec<u8> {
        (0..self.next() as usize % max).map(|_| self.next() as u8).collect()
    }
}

#[test]
fn random_input_never_panics() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let real = profile("Some phone").endpoint_info().unwrap();
    let msg = ShareFrame::with(share::INTRODUCTION, |v| {
        v.introduction = Some(Introduction { files: vec![Rogue::file(1, "a", 3)], ..Default::default() });
    })
    .encode_to_vec();
    for _ in 0..50_000 {
        let junk = rng.bytes(200);
        let text = String::from_utf8_lossy(&junk).into_owned();
        let _ = (EndpointInfo::parse(&junk), EndpointInfo::parse_txt(&text), endpoint_id_of(&text));
        let name = clean_name(&text);
        assert!(!name.is_empty() && !name.contains(['/', '\\', '\0']) && !name.starts_with('.'), "{name:?}");
        let mut bent = real.clone();
        let i = rng.next() as usize % bent.len();
        bent[i] = rng.next() as u8;
        bent.truncate(rng.next() as usize % (bent.len() + 1));
        let _ = EndpointInfo::parse(&bent);
        let mut bent = msg.clone();
        let i = rng.next() as usize % bent.len();
        bent[i] = rng.next() as u8;
        let _ = ShareFrame::decode(bent.as_slice());
        let _ = OfflineFrame::decode(junk.as_slice());
    }
}

#[test]
fn junk_connections_are_dropped_and_do_no_harm() {
    let dir = TempDir::new();
    let (r, addr, rx) = receiver(&dir);
    let mut rng = Rng(42);
    for i in 0..60 {
        let mut s = TcpStream::connect(addr).unwrap();
        let body = rng.bytes(300);
        if i % 3 == 0 {
            let _ = s.write_all(&body); // not even a frame
        } else {
            let _ = write_frame(&mut s, &body);
            let _ = write_frame(&mut s, &rng.bytes(300));
        }
        // Huge length, then silence.
        if i % 10 == 0 {
            let _ = s.write_all(&u32::MAX.to_be_bytes());
        }
        drop(s);
        thread::sleep(Duration::from_millis(5));
    }
    // Junk inside the encryption, from someone who got that far.
    for _ in 0..20 {
        let mut x = Rogue::connect(addr);
        let b = rng.bytes(400);
        x.frame(&chunk(1, PAYLOAD_BYTES, b.len() as i64, 0, 1, Some(b.into())));
        drop(x);
        thread::sleep(Duration::from_millis(20));
    }
    thread::sleep(Duration::from_millis(300));
    while let Ok(e) = rx.try_recv() {
        assert!(!is_request(&e), "junk asked a question: {e:?}");
    }
    // An honest sender still gets through.
    let (_s, tx) = send_to(addr, vec![out("a.txt", vec![1])]);
    until(&rx, is_request);
    for id in 1..200 {
        r.answer(id, true);
    }
    assert_eq!(ended(&tx), Event::Finished);
    assert_eq!(dir.names(), ["a.txt"]);
}

/// As in the Windows app: one device announces itself, the other finds it and sends. Needs a
/// network that carries multicast, so it isn't run by itself.
#[cfg(feature = "mdns")]
#[test]
#[ignore]
fn finds_a_device_and_sends_to_it() {
    let dir = TempDir::new();
    /// Passes on the questions.
    struct Asked(Mutex<mpsc::Sender<u64>>);
    impl Events for Asked {
        fn event(&self, id: u64, event: Event) {
            if is_request(&event) {
                let _ = self.0.lock().unwrap().send(id);
            }
        }
    }
    let (asked, questions) = mpsc::channel();
    let (ev_b, bx) = chan();
    let a = Hub::new(DeviceType::Laptop, Os::Windows, Arc::new(Asked(Mutex::new(asked))));
    let b = Hub::new(DeviceType::Laptop, Os::Windows, ev_b);
    let at = a.start_receiving("Receiver", Arc::new(Folder::new(&dir.0))).unwrap();
    let announcer = Announcer::start(&at.service_name, &at.txt, at.port).unwrap();
    let (tx, found) = mpsc::channel();
    let _browser = Browser::start(move |f| drop(tx.send(f))).unwrap();
    let next = || found.recv_timeout(Duration::from_secs(20)).unwrap();

    let addrs = loop {
        match next() {
            Found::Device { service_name, txt, addrs } if service_name == at.service_name => {
                assert_eq!(b.nearby(&service_name, &txt).unwrap().name, "Receiver");
                break addrs;
            }
            _ => {}
        }
    };
    let to: Vec<String> = addrs.iter().map(SocketAddr::to_string).collect();
    // Also the IPv6 ones, which name their network interface.
    assert!(to.iter().zip(&addrs).all(|(s, a)| s.parse() == Ok(*a)), "{to:?}");
    println!("found at {to:?}");
    b.send("Sender", to, None, vec![out("a.txt", vec![7; 100_000])], false).unwrap();
    a.answer(questions.recv_timeout(Duration::from_secs(20)).unwrap(), true);
    assert_eq!(ended(&bx), Event::Finished);
    assert_eq!(dir.names(), ["a.txt"]);

    drop(announcer);
    while !matches!(next(), Found::Gone { service_name } if service_name == at.service_name) {}
}

// ---- without a shared Wi-Fi ----

/// What the phone and this test agreed on (google/nearby's format, seen on a real phone).
#[test]
fn reads_real_bluetooth_announcements() {
    let hidden = "4a17235451493011322433c1da4578246ee23f7a174a8dbb542fb5";
    let full = "48fc9f5e0000002723fc9f5e545149301622b650abf15a08dafe43cf8c22f9a4f72c045246484e0ce67c20c31e00002fb5010085";
    let hex = |s: &str| -> Vec<u8> { s.as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap()).collect() };
    assert_eq!(ble::parse(b"VSAAADAKAgEDAAA0X8LTAIU"), Some(ble::Seen::Ask { psm: 133, version: 0x345f_c2d3 }));
    let Some(ble::Seen::Device { endpoint_id, info, psm }) = ble::parse(&hex(full)) else { panic!() };
    assert_eq!((endpoint_id.as_str(), info.name.as_deref(), info.device, psm), ("TQI0", Some("RFHN"), DeviceType::Phone, Some(133)));
    let Some(ble::Seen::Device { info, psm: None, .. }) = ble::parse(&hex(hidden)) else { panic!() };
    assert_eq!(info.name, None, "a hidden phone");

    // Ours, as others read it. It has to fit in an announcement of 31 bytes: 3 for the flags, 4
    // before the data.
    let p = profile("A name that is rather long");
    let a = BleAdvert::new(&p.endpoint_id, &p.endpoint_info().unwrap(), 0x1234).unwrap();
    assert_eq!(a.header.len(), 23);
    assert_eq!(a.short_header.len(), 17);
    assert_eq!(ble::parse(&a.short_header), ble::parse(&a.header));
    assert!(matches!(ble::parse(&a.header), Some(ble::Seen::Ask { psm: 0x1234, .. })));
    let Some(ble::Seen::Ask { version, .. }) = ble::parse(&a.short_header) else { panic!() };
    assert_eq!(version, crate::advert_version(&a.full), "which service was heard");
    let Some(ble::Seen::Device { endpoint_id, info, psm }) = ble::parse(&a.full) else { panic!() };
    assert_eq!((endpoint_id, info.name.unwrap(), psm), (p.endpoint_id_str(), p.name.clone(), Some(0x1234)));
    let a = BleAdvert::new(&p.endpoint_id, &p.endpoint_info().unwrap(), 0).unwrap();
    assert!(matches!(ble::parse(&a.header), Some(ble::Seen::Ask { psm: 0, .. })));
    assert!(matches!(ble::parse(&a.full), Some(ble::Seen::Device { psm: None, .. })));
}

#[cfg(unix)]
mod bluetooth {
    use super::*;
    use crate::{
        conn::{Conn, Msg},
        network::{BEARABLE, SMALL},
    };
    use std::{
        os::unix::net::UnixStream,
        sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    };

    /// A pretend Wi-Fi network on this computer.
    #[derive(Default)]
    struct Air {
        no_create: bool,
        /// As a PC.
        joins: bool,
        /// How many times joining fails.
        fails: Mutex<usize>,
        /// The network breaks as soon as it is in use.
        breaks: bool,
        /// As Android's own Quick Share.
        plain: bool,
        joined: Mutex<Vec<WifiNetwork>>,
        closed: AtomicUsize,
    }

    impl Network for Air {
        fn create(&self) -> Option<WifiNetwork> {
            (!self.no_create).then(|| WifiNetwork {
                direct: true,
                ssid: "DIRECT-qs-test".into(),
                password: "secret123".into(),
                frequency: 5180,
                gateway: [127, 0, 0, 1].into(),
            })
        }

        fn join(&self, n: &WifiNetwork, port: u16) -> Option<TcpStream> {
            self.joined.lock().unwrap().push(n.clone());
            let mut fails = self.fails.lock().unwrap();
            if *fails > 0 {
                *fails -= 1;
                return None;
            }
            let s = TcpStream::connect((n.gateway, port)).unwrap();
            if self.breaks {
                let s = s.try_clone().unwrap();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(300));
                    s.shutdown(std::net::Shutdown::Both)
                });
            }
            Some(s)
        }

        fn close(&self) {
            self.closed.fetch_add(1, SeqCst);
        }

        fn prefers_joining(&self) -> bool {
            self.joins
        }

        fn leaves_crypto_to_network(&self) -> bool {
            self.plain
        }
    }

    /// Refuses to write once either side has hung up. Linux and Android do that, a Mac doesn't.
    struct UntilHangUp(Box<dyn Write + Send>, Arc<AtomicBool>);

    impl Write for UntilHangUp {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.1.load(SeqCst) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            self.0.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    fn pair() -> (Link, Link) {
        let (a, b) = UnixStream::pair().unwrap();
        let over = Arc::new(AtomicBool::new(false));
        let end = |s| {
            let Link { read, write, close, bluetooth, gatt } = Link::channel(s).unwrap();
            let (write, over) = (Box::new(UntilHangUp(write, over.clone())), over.clone());
            let close = Arc::new(move || {
                over.store(true, SeqCst);
                close();
            });
            Link { read, write, close, bluetooth, gatt }
        };
        (end(a), end(b))
    }

    struct Sent {
        dir: TempDir,
        rx: mpsc::Receiver<Event>,
        tx: mpsc::Receiver<Event>,
        /// Of the receiving device.
        air: Arc<Air>,
        /// Of the sending one, which can be the same.
        from: Arc<Air>,
        _r: Receiver,
    }

    /// Sends one file from a device that is only connected by Bluetooth, up to the yes.
    fn send_one(air: Air, file: impl Into<Content>) -> Sent {
        send_through(pair(), air, file)
    }

    fn send_through(links: (Link, Link), air: Air, file: impl Into<Content>) -> Sent {
        let air = Arc::new(air);
        send_between(links, air.clone(), air, file)
    }

    fn send_between((here, there): (Link, Link), from: Arc<Air>, air: Arc<Air>, file: impl Into<Content>) -> Sent {
        let dir = TempDir::new();
        let (r, _, rx) = receiver(&dir);
        r.bluetooth_advert(77).unwrap();
        r.accept_bluetooth(there, air.clone());
        let (ev, tx) = chan();
        let net = from.clone();
        let open = move || ble::connect(here, net);
        crate::send::send_over(1, open, profile("Sender"), file, None, ev).unwrap();
        let Event::Request { total, moves, .. } = until(&rx, is_request) else { panic!() };
        assert_eq!(moves, total > SMALL);
        r.answer(1, true);
        Sent { dir, rx, tx, air, from, _r: r }
    }

    impl Sent {
        fn closed(&self) -> bool {
            let until = Instant::now() + Duration::from_secs(5);
            let each = if Arc::ptr_eq(&self.air, &self.from) { 2 } else { 1 };
            let closed = || [&self.air, &self.from].iter().all(|a| a.closed.load(SeqCst) >= each);
            while !closed() && Instant::now() < until {
                thread::sleep(Duration::from_millis(10));
            }
            closed()
        }
    }

    /// Two ends of GATT characteristics with room for `a` and `b` bytes, and what passes between.
    fn gatt_ends(a: usize, b: usize) -> (Gatt, Gatt) {
        type Out = Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>>;
        let ((to_b, from_a), (to_a, from_b)) = (mpsc::channel(), mpsc::channel());
        let outs: [Out; 2] = [Arc::new(Mutex::new(Some(to_b))), Arc::new(Mutex::new(Some(to_a)))];
        let end = |out: Out, packets, max_packet| {
            let outs = outs.clone();
            Gatt {
                send: Box::new(move |p| {
                    assert!(p.len() <= a.min(b) || p[0] & 0x80 != 0);
                    out.lock().unwrap().as_ref().is_some_and(|o| o.send(p.to_vec()).is_ok())
                }),
                packets,
                max_packet,
                max_reply: max_packet,
                close: Arc::new(move || outs.iter().for_each(|o| *o.lock().unwrap() = None)),
            }
        };
        (end(outs[0].clone(), from_b, a), end(outs[1].clone(), from_a, b))
    }

    fn gatt_pair(a: usize, b: usize) -> (Link, Link) {
        let (here, there) = gatt_ends(a, b);
        let there = thread::spawn(move || Link::gatt(there, false).unwrap());
        (Link::gatt(here, true).unwrap(), there.join().unwrap())
    }

    #[test]
    fn text_stays_on_bluetooth() {
        for links in [pair(), gatt_pair(100, 20)] {
            let text = "kopi ☕ ".repeat(2_000);
            let s = send_through(links, Air::default(), text.clone());
            assert_eq!(until(&s.rx, |e| matches!(e, Event::Text(_))), Event::Text(text));
            assert_eq!((ended(&s.rx), ended(&s.tx)), (Event::Finished, Event::Finished));
            assert!(s.air.joined.lock().unwrap().is_empty() && s.dir.names().is_empty());
        }
    }

    #[test]
    fn gatt_packets_match_reference() {
        let (mut here, there) = gatt_ends(185, 23);
        (here.send)(&[0x80, 0, 1, 0, 1, 0, 185]);
        let mut l = Link::gatt(there, false).unwrap();
        assert_eq!(here.packets.recv().unwrap(), [0x81, 0, 1, 0, 23]);
        let message: Vec<u8> = (0..50).collect();
        l.write.write_all(&[&[0, 0, 0, 50], &message[..]].concat()).unwrap();
        l.write.flush().unwrap();
        // The second packet is number 1, and it begins the message.
        for want in [[&[0x18], &message[..22]].concat(), [&[0x20], &message[22..44]].concat(), [&[0x34], &message[44..]].concat()] {
            assert_eq!(here.packets.recv().unwrap(), want);
        }
        (here.send)(&[0x1C, 7, 8, 9]);
        let mut got = [0; 7];
        l.read.read_exact(&mut got).unwrap();
        assert_eq!(got, [0, 0, 0, 3, 7, 8, 9]);
        // One is missing.
        (here.send)(&[0x3C, 1]);
        assert!(l.read.read(&mut got).is_err());
    }

    #[test]
    fn files_go_through_gatt_and_move_to_wifi() {
        for (size, moves) in [(SMALL as u32, false), (3_000_000, true)] {
            let data: Vec<u8> = (0..size).map(|i| (i * 7 / 3) as u8).collect();
            let s = send_through(gatt_pair(512, 244), Air::default(), out("a.bin", data.clone()));
            assert_eq!((ended(&s.tx), ended(&s.rx)), (Event::Finished, Event::Finished));
            assert!(fs::read(s.dir.0.join("a.bin")).unwrap() == data);
            assert_eq!(!s.air.joined.lock().unwrap().is_empty(), moves);
            assert!(s.closed());
        }
    }

    #[test]
    fn gatt_replies_can_be_small() {
        for (max_packet, longest) in [(512, 101), (20, 20)] {
            let (mut here, mut there) = gatt_ends(max_packet, 512);
            here.max_reply = GATT_SMALL;
            let (out, seen) = mpsc::channel();
            let mut send = there.send;
            there.send = Box::new(move |p| {
                assert!(p.len() <= GATT_SMALL);
                send(p)
            });
            let mut send = here.send;
            here.send = Box::new(move |p| {
                let _ = out.send(p.len());
                send(p)
            });
            let there = thread::spawn(move || Link::gatt(there, false).unwrap());
            let mut ends = [Link::gatt(here, true).unwrap(), there.join().unwrap()];
            let message = [&[0, 0, 0, 100], &[7; 100][..]].concat();
            for (from, to) in [(0, 1), (1, 0)] {
                ends[from].write.write_all(&message).unwrap();
                ends[from].write.flush().unwrap();
                let mut got = [0; 104];
                ends[to].read.read_exact(&mut got).unwrap();
                assert_eq!(got[..], message);
            }
            assert_eq!(seen.try_iter().max(), Some(longest));
        }
    }

    #[test]
    fn random_gatt_input_never_panics() {
        let mut rng = Rng(0x0BAD_CAFE_1234_5678);
        for i in 0..400 {
            let (mut here, there) = gatt_ends(512, 512);
            if i % 2 == 0 {
                (here.send)(&[0x80, 0, 1, 0, 1, 0, 100]);
            }
            for n in 0..20u8 {
                let mut p = rng.bytes(60);
                if let Some(h) = p.first_mut().filter(|_| i % 4 == 0) {
                    *h = *h & 0x0F | ((n + 1) & 7) << 4;
                }
                (here.send)(&p);
            }
            (here.close)();
            if let Ok(mut l) = Link::gatt(there, false) {
                while let Ok(1..) = l.read.read(&mut [0; 64]) {}
            }
        }
    }

    #[test]
    fn asks_who_is_there() {
        let dir = TempDir::new();
        let (r, _, _rx) = receiver(&dir);
        let a = r.bluetooth_advert(77).unwrap();
        let (here, there) = pair();
        r.accept_bluetooth(there, Arc::new(Air::default()));
        assert_eq!(ble::fetch(here).ok(), ble::parse(&a.full));
    }

    #[test]
    fn small_files_stay_on_bluetooth() {
        let data: Vec<u8> = (0..SMALL as u32).map(|i| (i * 7 / 3) as u8).collect();
        let s = send_one(Air::default(), out("a.bin", data.clone()));
        assert_eq!((ended(&s.tx), ended(&s.rx)), (Event::Finished, Event::Finished));
        assert!(fs::read(s.dir.0.join("a.bin")).unwrap() == data);
        assert!(s.air.joined.lock().unwrap().is_empty());
        assert!(s.closed());
    }

    #[test]
    fn the_network_can_take_over_the_encryption() {
        for tell in [false, true] {
            let data: Vec<u8> = (0..20_000_000u32).map(|i| (i * 7 / 3) as u8).collect();
            let s = send_one(Air { plain: tell, ..Air::default() }, out("a.bin", data.clone()));
            assert_eq!((ended(&s.tx), ended(&s.rx)), (Event::Finished, Event::Finished));
            assert!(fs::read(s.dir.0.join("a.bin")).unwrap() == data);
        }
    }

    #[test]
    fn big_files_move_to_wifi() {
        for fails in [0, 1] {
            let data: Vec<u8> = (0..20_000_000u32).map(|i| (i * 7 / 3) as u8).collect();
            let air = Air { fails: fails.into(), ..Air::default() };
            let s = send_one(air, out("a.bin", data.clone()));
            assert_eq!((ended(&s.tx), ended(&s.rx)), (Event::Finished, Event::Finished));
            assert!(fs::read(s.dir.0.join("a.bin")).unwrap() == data);
            // Wi-Fi Direct first. If that fails, the same network as a hotspot.
            let joined: Vec<bool> = s.air.joined.lock().unwrap().iter().map(|n| n.direct).collect();
            assert_eq!(joined, [true, false][..=fails]);
            assert!(s.closed(), "the network is removed on both sides");
        }
    }

    /// How often each side joined the other's network: the sending one, then the receiving one.
    fn joins(s: &Sent) -> (usize, usize) {
        (s.from.joined.lock().unwrap().len(), s.air.joined.lock().unwrap().len())
    }

    #[test]
    fn the_sending_device_can_make_the_network() {
        for plain in [false, true] {
            let data: Vec<u8> = (0..20_000_000u32).map(|i| (i * 7 / 3) as u8).collect();
            let phone = Arc::new(Air { plain, ..Air::default() });
            let pc = Arc::new(Air { joins: true, no_create: true, ..Air::default() });
            let s = send_between(pair(), phone, pc, out("a.bin", data.clone()));
            assert_eq!((ended(&s.tx), ended(&s.rx)), (Event::Finished, Event::Finished));
            assert!(fs::read(s.dir.0.join("a.bin")).unwrap() == data);
            assert_eq!(joins(&s), (0, 1));
            assert!(s.closed());
        }
    }

    #[test]
    fn the_receiving_device_makes_the_network_if_the_other_cannot() {
        // The phone finds out that it can't, or the other device is a PC too and never could.
        for from in [Air { no_create: true, ..Air::default() }, Air { joins: true, ..Air::default() }] {
            let data: Vec<u8> = (0..5_000_000u32).map(|i| (i * 7 / 3) as u8).collect();
            let pc = Arc::new(Air { joins: true, ..Air::default() });
            let s = send_between(pair(), Arc::new(from), pc, out("a.bin", data.clone()));
            assert_eq!((ended(&s.tx), ended(&s.rx)), (Event::Finished, Event::Finished));
            assert!(fs::read(s.dir.0.join("a.bin")).unwrap() == data);
            assert_eq!(joins(&s), (1, 0));
            assert!(s.closed());
        }
    }

    #[test]
    fn a_receiving_device_tries_both_kinds_of_network() {
        let pc = Arc::new(Air { joins: true, fails: 1.into(), ..Air::default() });
        let s = send_between(pair(), Arc::default(), pc, out("a.bin", vec![7; 5_000_000]));
        assert_eq!((ended(&s.tx), ended(&s.rx)), (Event::Finished, Event::Finished));
        assert_eq!(joins(&s), (0, 2));
    }

    #[test]
    fn without_a_network_big_files_fail_clearly() {
        for air in [Air { no_create: true, ..Air::default() }, Air { fails: 9.into(), ..Air::default() }] {
            let s = send_one(air, out("a.bin", vec![7; BEARABLE as usize + 1]));
            assert_eq!(ended(&s.rx), Event::Failed(Error::NoLink));
            assert_eq!(ended(&s.tx), Event::Failed(Error::NoLink));
            assert!(s.dir.names().is_empty());
            assert!(s.closed());
        }
    }

    #[test]
    fn without_a_network_smaller_files_use_bluetooth() {
        let data: Vec<u8> = (0..BEARABLE as u32).map(|i| (i * 7 / 3) as u8).collect();
        let airs = [Air { no_create: true, ..Air::default() }, Air { fails: 9.into(), ..Air::default() }];
        let all = airs.map(|air| send_one(air, out("a.bin", data.clone())));
        for s in all {
            assert_eq!((ended(&s.tx), ended(&s.rx)), (Event::Finished, Event::Finished));
            assert!(fs::read(s.dir.0.join("a.bin")).unwrap() == data);
            assert!(s.closed());
        }
    }

    #[test]
    fn a_network_that_breaks_leaves_nothing() {
        let s = send_one(Air { breaks: true, ..Air::default() }, endless());
        assert_eq!((ended(&s.tx), ended(&s.rx)), (Event::Failed(Error::Lost), Event::Failed(Error::Lost)));
        assert!(s.dir.names().is_empty());
        assert!(s.closed());
    }

    #[test]
    fn cancelling_while_the_network_is_made() {
        let (dir, air) = (TempDir::new(), Arc::new(Air { fails: 9.into(), ..Air::default() }));
        let (r, _, rx) = receiver(&dir);
        r.bluetooth_advert(77).unwrap();
        let (here, there) = pair();
        r.accept_bluetooth(there, air.clone());
        let (ev, tx) = chan();
        let net = air.clone();
        let s = crate::send::send_over(1, move || ble::connect(here, net), profile("S"), vec![endless()], None, ev).unwrap();
        until(&rx, is_request);
        s.cancel();
        assert_eq!((ended(&tx), ended(&rx)), (Event::Failed(Error::Cancelled), Event::Failed(Error::PeerCancelled)));
    }

    /// Both sides keep sending while the connection moves, as some phones do.
    #[test]
    fn moving_loses_and_repeats_nothing() {
        let (a, b) = pair();
        let air = Arc::new(Air::default());
        let net = air.clone();
        let deadline = Instant::now() + Duration::from_secs(20);
        let done = Arc::new(std::sync::Barrier::new(2));
        let run = move |link: Link, server: bool, done: &std::sync::Barrier| {
            let k = keys([1; 32], [2; 32], server);
            let mut c = Conn::start(link, &k, Os::Android, "ABCD".into(), "ABCD".into(), Arc::default(), deadline).unwrap();
            if server {
                c.find_network(u64::MAX, &[medium::WIFI_HOTSPOT], &[], &Default::default()).unwrap();
            }
            const N: i64 = 3000;
            let (mut sent, mut got, mut sent_slow, mut got_slow) = (0, 0, 0, 0);
            while sent < N || got < N {
                assert!(Instant::now() < deadline, "sent {sent}, got {got}");
                if sent < N {
                    c.send(&chunk(5, PAYLOAD_FILE, 1 << 40, sent, 0, Some(vec![1; 10].into()))).unwrap();
                    sent += 1;
                    sent_slow += i64::from(c.is_slow());
                }
                while let Some(m) = c.poll(Duration::ZERO).unwrap() {
                    let Msg::Chunk(m) = m else { panic!() };
                    assert_eq!(m.offset, got);
                    got += 1;
                    got_slow += i64::from(c.is_slow());
                }
                thread::sleep(Duration::from_micros(200));
            }
            assert!(!c.is_slow());
            // Neither hangs up before the other has everything.
            done.wait();
            (0 < sent_slow && sent_slow < N, 0 < got_slow && got_slow < N)
        };
        let (other, server_done) = (run, done.clone());
        let server = thread::spawn(move || other(ble::serve(b, net, &[]).unwrap(), true, &server_done));
        // Both before and after the move, in both directions.
        assert_eq!(run(ble::connect(a, air).unwrap(), false, &done), (true, true));
        assert_eq!(server.join().unwrap(), (true, true));
    }

    /// The device that is done with Bluetooth first closes it, before the other one has confirmed
    /// the last packet.
    #[test]
    fn the_last_packet_counts_after_a_hang_up() {
        let (a, b) = pair();
        let server = thread::spawn(move || ble::serve(b, Arc::new(Air::default()), &[]).unwrap());
        let mut a = ble::connect(a, Arc::new(Air::default())).unwrap();
        let mut b = server.join().unwrap();
        write_frame(&mut a.write, b"last").unwrap();
        (a.close)();
        let until = Instant::now() + Duration::from_secs(5);
        assert_eq!(read_frame(&mut *b.read, 100, until).unwrap(), &b"last"[..]);
        assert!(read_frame(&mut *b.read, 100, until).is_err());
    }

    #[test]
    fn random_bluetooth_input_never_panics() {
        let mut rng = Rng(0x1234_5678_9ABC_DEF1);
        let real = ble::BleAdvert::new(b"ABCD", &profile("Phone").endpoint_info().unwrap(), 7).unwrap();
        for _ in 0..20_000 {
            let _ = ble::parse(&rng.bytes(80));
            let mut x = real.full.clone();
            let at = rng.next() as usize % x.len();
            x[at] = rng.next() as u8;
            x.truncate(rng.next() as usize % (x.len() + 1));
            let _ = ble::parse(&x);
        }
        for i in 0..40 {
            let (here, mut there) = pair();
            let mut junk = rng.bytes(200);
            if i % 2 == 0 {
                junk.splice(..0, [0, 0, 0, 1, 23]);
            }
            there.write.write_all(&junk).unwrap();
            (there.close)();
            if let Ok(mut l) = ble::connect(here, Arc::new(Air::default())) {
                assert!(read_frame(&mut *l.read, 1 << 20, Instant::now() + Duration::from_secs(5)).is_err());
            }
        }
    }
}
