//! Quick Share for the Mac and Android apps: hands the `quickshare` crate through UniFFI. It is
//! in this library only because two Rust libraries in one app could clash. It uses nothing of the
//! mesh, and works without a running node. The Windows app uses the crate directly.

use quickshare::{
    ByBluetooth, DeviceType, Error, Event, Events, Folder, Hub, Link, Nearby, NearbyBluetooth, Network, Os, OutFile,
    Sink, Storage, WifiNetwork,
};
use std::{
    fs::File,
    io::{self, Write},
    sync::Arc,
};

#[derive(Debug, thiserror::Error)]
pub enum QuickShareError {
    /// In words, for the screen.
    #[error("{0}")]
    Failed(String),
}

fn failed(sending: bool) -> impl Fn(Error) -> QuickShareError {
    move |e| QuickShareError::Failed(e.explain(sending).into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickShareKind {
    Unknown,
    Phone,
    Tablet,
    Laptop,
}

impl From<DeviceType> for QuickShareKind {
    fn from(d: DeviceType) -> Self {
        match d {
            DeviceType::Unknown => Self::Unknown,
            DeviceType::Phone => Self::Phone,
            DeviceType::Tablet => Self::Tablet,
            DeviceType::Laptop => Self::Laptop,
        }
    }
}

#[derive(Clone, Debug)]
pub struct QuickShareFile {
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct QuickShareDevice {
    pub id: String,
    pub name: String,
    pub kind: QuickShareKind,
    pub scanned: bool,
}

#[derive(Clone, Debug)]
pub struct QuickShareAnnouncement {
    pub service_name: String,
    pub txt: String,
    pub port: u16,
}

#[derive(Clone, Debug)]
pub enum QuickShareEvent {
    Request { device: String, kind: QuickShareKind, code: String, files: Vec<QuickShareFile>, total: u64 },
    Code { code: String },
    Accepted,
    Progress { done: u64, total: u64, bytes_per_sec: u64 },
    FileSaved { name: String, place: String },
    Finished,
    Failed { why: String, network: bool },
}

/// A file the app opened, for Android, where picked files have no path. Closed here.
#[derive(Clone, Debug)]
pub struct QuickShareOpenFile {
    pub name: String,
    pub size: u64,
    pub fd: i32,
}

/// Where a file that arrives is written. `place` is its address, such as a content URI.
#[derive(Clone, Debug)]
pub struct QuickShareSlot {
    pub place: String,
    pub fd: i32,
}

/// Saves received files the app's own way, for Android's shared Downloads folder.
pub trait QuickShareStorage: Send + Sync {
    fn free_space(&self) -> Option<u64>;
    /// A new, hidden file open for writing. It is closed here.
    fn create(&self, name: String) -> Option<QuickShareSlot>;
    /// The file is complete: show it. False if that failed.
    fn finish(&self, place: String) -> bool;
    /// The file won't be completed: delete it.
    fn discard(&self, place: String);
}

struct AppStorage(Arc<dyn QuickShareStorage>);

impl Storage for AppStorage {
    fn free_space(&self) -> Option<u64> {
        self.0.free_space()
    }

    fn create(&self, name: &str, _mime: &str) -> io::Result<Box<dyn Sink>> {
        let slot = self.0.create(name.into()).ok_or(io::ErrorKind::Other)?;
        let storage = self.0.clone();
        match owned(slot.fd) {
            Some(f) => Ok(Box::new(AppSink { storage, file: Some(f), place: Some(slot.place) })),
            None => {
                storage.discard(slot.place);
                Err(io::ErrorKind::Other.into())
            }
        }
    }
}

struct AppSink {
    storage: Arc<dyn QuickShareStorage>,
    file: Option<File>,
    /// None once the file is complete.
    place: Option<String>,
}

impl Write for AppSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file.as_mut().ok_or(io::ErrorKind::NotConnected)?.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().ok_or(io::ErrorKind::NotConnected)?.flush()
    }
}

impl Sink for AppSink {
    fn finish(mut self: Box<Self>) -> io::Result<String> {
        // Closed first, so that the system sees its full size.
        drop(self.file.take());
        let place = self.place.clone().ok_or(io::ErrorKind::NotConnected)?;
        if !self.storage.finish(place.clone()) {
            return Err(io::ErrorKind::Other.into());
        }
        self.place = None;
        Ok(place)
    }
}

impl Drop for AppSink {
    fn drop(&mut self) {
        drop(self.file.take());
        if let Some(p) = self.place.take() {
            self.storage.discard(p);
        }
    }
}

/// Takes over a file descriptor that the app gave away.
#[cfg(unix)]
fn owned(fd: i32) -> Option<File> {
    use std::os::fd::{FromRawFd, OwnedFd};
    // SAFETY: the app detached it, so nothing else owns or closes it.
    (fd >= 0).then(|| File::from(unsafe { OwnedFd::from_raw_fd(fd) }))
}

#[cfg(not(unix))]
fn owned(_fd: i32) -> Option<File> {
    None
}

// ---- without a shared Wi-Fi (Android) ----

/// What to send out by Bluetooth while receiving is on.
#[derive(Clone, Debug)]
pub struct QuickShareBleAdvert {
    pub header: Vec<u8>,
    pub full: Vec<u8>,
}

/// See `NearbyBluetooth`: without a device, it has to be asked.
#[derive(Clone, Debug)]
pub struct QuickShareBleDevice {
    pub device: Option<QuickShareDevice>,
    pub psm: u16,
    pub version: u32,
}

#[derive(Clone, Debug)]
pub struct QuickShareNetwork {
    pub direct: bool,
    pub ssid: String,
    pub password: String,
    pub frequency: i32,
    pub gateway: String,
}

/// One connection over Bluetooth, and the temporary Wi-Fi network it moves to. The app gives away
/// the file descriptors it returns; -1 means it failed.
pub trait QuickShareBluetooth: Send + Sync {
    fn open_channel(&self) -> i32;
    fn create_network(&self) -> Option<QuickShareNetwork>;
    fn join_network(&self, network: QuickShareNetwork, port: u16) -> i32;
    fn close(&self);
}

struct AppNetwork(Arc<dyn QuickShareBluetooth>);

impl Network for AppNetwork {
    fn create(&self) -> Option<WifiNetwork> {
        let n = self.0.create_network()?;
        Some(WifiNetwork {
            direct: n.direct,
            ssid: n.ssid,
            password: n.password,
            frequency: n.frequency,
            gateway: n.gateway.parse().ok()?,
        })
    }

    fn join(&self, n: &WifiNetwork, port: u16) -> Option<std::net::TcpStream> {
        let n = QuickShareNetwork {
            direct: n.direct,
            ssid: n.ssid.clone(),
            password: n.password.clone(),
            frequency: n.frequency,
            gateway: n.gateway.to_string(),
        };
        socket(self.0.join_network(n, port))
    }

    fn close(&self) {
        self.0.close();
    }
}

#[cfg(unix)]
fn socket(fd: i32) -> Option<std::net::TcpStream> {
    owned(fd).map(|f| std::os::fd::OwnedFd::from(f).into())
}

#[cfg(unix)]
fn channel(fd: i32) -> Option<Link> {
    Link::channel(std::os::fd::OwnedFd::from(owned(fd)?).into()).ok()
}

#[cfg(not(unix))]
fn socket(_fd: i32) -> Option<std::net::TcpStream> {
    None
}

#[cfg(not(unix))]
fn channel(_fd: i32) -> Option<Link> {
    None
}

impl From<Nearby> for QuickShareDevice {
    fn from(n: Nearby) -> Self {
        Self { id: n.id, name: n.name, kind: n.kind.into(), scanned: n.scanned }
    }
}

impl From<NearbyBluetooth> for QuickShareBleDevice {
    fn from(n: NearbyBluetooth) -> Self {
        match n {
            NearbyBluetooth::Ask { psm, version } => Self { device: None, psm, version },
            NearbyBluetooth::Device { device, psm } => Self { device: Some(device.into()), psm, version: 0 },
        }
    }
}

pub trait QuickShareEvents: Send + Sync {
    fn on_event(&self, id: u64, event: QuickShareEvent);
}

struct Forward(Box<dyn QuickShareEvents>);

impl Events for Forward {
    fn event(&self, id: u64, event: Event) {
        self.0.on_event(
            id,
            match event {
                Event::Request { device, kind, code, files, total, .. } => QuickShareEvent::Request {
                    device: device.filter(|d| !d.is_empty()).unwrap_or_else(|| "Unnamed device".into()),
                    kind: kind.into(),
                    code,
                    files: files.into_iter().map(|f| QuickShareFile { name: f.name, size: f.size }).collect(),
                    total,
                },
                Event::Code(code) => QuickShareEvent::Code { code },
                Event::Accepted => QuickShareEvent::Accepted,
                Event::Progress { done, total, bytes_per_sec } => {
                    QuickShareEvent::Progress { done, total, bytes_per_sec }
                }
                Event::FileSaved { name, place } => QuickShareEvent::FileSaved { name, place },
                Event::Finished => QuickShareEvent::Finished,
                Event::Failed(e) => QuickShareEvent::Failed { network: e.is_network(), why: e.explain(quickshare::is_sending(id)).into() },
            },
        );
    }
}

pub struct QuickShare {
    hub: Hub,
}

impl QuickShare {
    pub fn new(events: Box<dyn QuickShareEvents>) -> Self {
        let (device, os) = if cfg!(target_os = "android") {
            (DeviceType::Phone, Os::Android)
        } else {
            (DeviceType::Laptop, Os::Apple)
        };
        Self { hub: Hub::new(device, os, Arc::new(Forward(events))) }
    }

    pub fn start_receiving(&self, name: String, folder: String) -> Result<QuickShareAnnouncement, QuickShareError> {
        self.receive(name, Arc::new(Folder::new(folder)))
    }

    fn receive(&self, name: String, storage: Arc<dyn Storage>) -> Result<QuickShareAnnouncement, QuickShareError> {
        let a = self.hub.start_receiving(&name, storage).map_err(failed(false))?;
        Ok(QuickShareAnnouncement { service_name: a.service_name, txt: a.txt, port: a.port })
    }

    pub fn stop_receiving(&self) {
        self.hub.stop_receiving();
    }

    /// As `start_receiving`, with the app saving the files.
    pub fn start_receiving_into(
        &self,
        name: String,
        storage: Box<dyn QuickShareStorage>,
    ) -> Result<QuickShareAnnouncement, QuickShareError> {
        self.receive(name, Arc::new(AppStorage(Arc::from(storage))))
    }

    /// For when the app quits: ends everything, and waits for it up to 2 seconds.
    pub fn shut_down(&self) {
        self.hub.shut_down();
    }

    pub fn answer(&self, id: u64, accept: bool) {
        self.hub.answer(id, accept);
    }

    pub fn cancel(&self, id: u64) {
        self.hub.cancel(id);
    }

    pub fn new_code(&self) -> Result<Vec<Vec<bool>>, QuickShareError> {
        self.hub.new_code().map_err(failed(true))
    }

    pub fn forget_code(&self) {
        self.hub.forget_code();
    }

    pub fn nearby(&self, service_name: String, txt: String) -> Option<QuickShareDevice> {
        self.hub.nearby(&service_name, &txt).map(Into::into)
    }

    pub fn bluetooth_advert(&self, psm: u16) -> Result<QuickShareBleAdvert, QuickShareError> {
        let a = self.hub.bluetooth_advert(psm).map_err(failed(false))?;
        Ok(QuickShareBleAdvert { header: a.header, full: a.full })
    }

    pub fn accept_bluetooth(&self, fd: i32, bluetooth: Box<dyn QuickShareBluetooth>) {
        if let Some(link) = channel(fd) {
            self.hub.accept_bluetooth(link, Arc::new(AppNetwork(Arc::from(bluetooth))));
        }
    }

    pub fn nearby_bluetooth(&self, service_data: Vec<u8>) -> Option<QuickShareBleDevice> {
        self.hub.nearby_bluetooth(&service_data).map(Into::into)
    }

    pub fn ask_bluetooth(&self, fd: i32, psm: u16) -> Option<QuickShareBleDevice> {
        self.hub.ask_bluetooth(channel(fd)?, psm).map(Into::into)
    }

    pub fn send_paths(
        &self,
        name: String,
        to: Vec<String>,
        paths: Vec<String>,
        scanned: bool,
    ) -> Result<u64, QuickShareError> {
        let files = paths.iter().map(|p| OutFile::open(p.as_ref())).collect::<Result<_, _>>().map_err(failed(true))?;
        self.hub.send(&name, to, None, files, scanned).map_err(failed(true))
    }

    /// As `send_paths`, for files that are open already. They are closed here in any case.
    pub fn send_open_files(
        &self,
        name: String,
        to: Vec<String>,
        bluetooth: Option<Box<dyn QuickShareBluetooth>>,
        files: Vec<QuickShareOpenFile>,
        scanned: bool,
    ) -> Result<u64, QuickShareError> {
        // All of them first, so that none stays open when one is bad.
        let open: Vec<_> = files.into_iter().map(|f| (owned(f.fd), f.name, f.size)).collect();
        let files = open
            .into_iter()
            .map(|(file, name, size)| {
                let data: Box<dyn io::Read + Send> = Box::new(file.ok_or(Error::File)?);
                Ok(OutFile { mime: quickshare::mime_of(&name).into(), name, size, data })
            })
            .collect::<Result<_, _>>()
            .map_err(failed(true))?;
        let bluetooth = bluetooth.map(|b| {
            let b: Arc<dyn QuickShareBluetooth> = Arc::from(b);
            let network = Arc::new(AppNetwork(b.clone()));
            let by: ByBluetooth = (Box::new(move || channel(b.open_channel())), network);
            by
        });
        self.hub.send(&name, to, bluetooth, files, scanned).map_err(failed(true))
    }
}

pub fn quick_share_service_type() -> String {
    quickshare::SERVICE_TYPE.into()
}
