//! Quick Share: files and copied text to and from any nearby device that has it. Separate from the core on purpose:
//! it knows no peers, contacts or chats. The `quickshare` crate does the transfers, as in the Mac
//! and Android apps; what is on screen is kept in `quickshare.svelte.ts`.

use crate::quick_share_near as near;
use quickshare::{
    Announcer, Browser, Content, DeviceType, Error, Event, Events, Folder, Found, Hub, Link, Nearby, Network, Os, OutFile,
    TextInfo, MAX_TEXT_BYTES,
};
use serde::Serialize;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

type Res<T> = Result<T, String>;

pub struct QuickShare {
    hub: Arc<Hub>,
    announcer: Mutex<Option<Announcer>>,
    /// The same for Bluetooth.
    heard: Mutex<Heard>,
    looking: Mutex<Looking>,
    /// Paths from Explorer's "Send to" menu, until the screen takes them.
    shared: Mutex<Vec<String>>,
}

/// What comes before the paths when Explorer's "Send to" menu starts TerraLink.
const SHARE_ARG: &str = "--share";

#[derive(Default)]
struct Heard {
    host: Option<near::Host>,
    /// Counts up with each change, because a host takes a while to start.
    round: u64,
}

#[derive(Default)]
struct Looking {
    browser: Option<Browser>,
    /// Counts up with each browser, so that a late word from an earlier one is recognised.
    round: u64,
    /// Service name → its TXT value and addresses.
    found: HashMap<String, (String, Vec<SocketAddr>)>,
    /// Devices without a shared Wi-Fi.
    near: Option<near::Finder>,
}

#[derive(Serialize, Clone)]
pub struct Device {
    id: String,
    name: String,
    kind: &'static str,
    /// It scanned our code: send to it without asking further.
    scanned: bool,
    /// Found only by Bluetooth.
    bluetooth: bool,
}

impl Device {
    fn new(n: Nearby, bluetooth: bool) -> Self {
        Self { id: n.id, name: n.name, kind: kind(n.kind), scanned: n.scanned, bluetooth }
    }
}

#[derive(Serialize, Clone)]
pub struct FileItem {
    name: String,
    size: u64,
}

/// What may be said of a text before it is accepted.
#[derive(Serialize, Clone)]
pub struct TextAbout {
    link: bool,
    /// A link's website, or how long the text is.
    title: String,
    size: u64,
}

impl From<TextInfo> for TextAbout {
    fn from(t: TextInfo) -> Self {
        Self { link: t.link, title: t.title, size: t.size }
    }
}

#[derive(Serialize)]
pub struct Picked {
    path: String,
    name: String,
    size: u64,
}

#[derive(Serialize, Clone)]
struct Update {
    id: u64,
    #[serde(flatten)]
    event: UiEvent,
}

/// What a transfer that started over Bluetooth needs of this PC's Wi-Fi.
#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum WifiNeed {
    /// Nothing more, or it stays on Bluetooth.
    Nothing,
    /// It leaves the Wi-Fi it is on.
    Leave,
    /// The Wi-Fi is switched off.
    TurnOn,
    /// This PC has no Wi-Fi.
    Missing,
}

fn wifi_need(moves: bool) -> WifiNeed {
    if !moves {
        return WifiNeed::Nothing;
    }
    match near::radio_on() {
        None => WifiNeed::Missing,
        Some(false) => WifiNeed::TurnOn,
        Some(true) if near::on_wifi() => WifiNeed::Leave,
        Some(true) => WifiNeed::Nothing,
    }
}

#[derive(Serialize, Clone)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum UiEvent {
    /// `text` comes instead of `files`. `wifi`: what these files need of this PC's Wi-Fi.
    Request {
        device: String,
        kind: &'static str,
        code: String,
        files: Vec<FileItem>,
        text: Option<TextAbout>,
        total: u64,
        wifi: WifiNeed,
    },
    Code { code: String },
    Accepted,
    Progress { done: u64, bytes_per_sec: u64 },
    Saved { name: String, place: String },
    Text { text: String, about: TextAbout },
    Finished,
    /// `network`: better Wi-Fi may help.
    Failed { why: &'static str, network: bool },
}

fn kind(d: DeviceType) -> &'static str {
    match d {
        DeviceType::Unknown => "unknown",
        DeviceType::Phone => "phone",
        DeviceType::Tablet => "tablet",
        DeviceType::Laptop => "laptop",
    }
}

fn words(sending: bool) -> impl Fn(Error) -> String {
    move |e| e.explain(sending).into()
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct ToUi(AppHandle);

impl Events for ToUi {
    fn event(&self, id: u64, event: Event) {
        let event = match event {
            Event::Request { device, kind: k, code, files, text, total, moves } => UiEvent::Request {
                device: device.filter(|d| !d.is_empty()).unwrap_or_else(|| "Unnamed device".into()),
                kind: kind(k),
                code,
                files: files.into_iter().map(|f| FileItem { name: f.name, size: f.size }).collect(),
                text: text.map(Into::into),
                total,
                wifi: wifi_need(moves),
            },
            Event::Code(code) => UiEvent::Code { code },
            Event::Accepted => UiEvent::Accepted,
            Event::Progress { done, bytes_per_sec, .. } => UiEvent::Progress { done, bytes_per_sec },
            Event::FileSaved { name, place } => UiEvent::Saved { name, place },
            Event::Text(text) => UiEvent::Text { about: TextInfo::of(&text).into(), text },
            Event::Finished => {
                near::failed_for_radio();
                UiEvent::Finished
            }
            Event::Failed(e) => {
                let sending = quickshare::is_sending(id);
                match (near::failed_for_radio() && e.is_network(), sending) {
                    (true, true) => UiEvent::Failed { network: false, why: "Turn on Wi-Fi on this PC, then send the files again." },
                    (true, false) => UiEvent::Failed { network: false, why: "Turn on Wi-Fi on this PC, then have the files sent again." },
                    _ => UiEvent::Failed { network: e.is_network(), why: e.explain(sending) },
                }
            }
        };
        let _ = self.0.emit("quick-share", Update { id, event });
    }

    fn debug(&self, _id: u64, step: &str) {
        near::log(step.into());
    }
}

impl QuickShare {
    pub fn new(app: AppHandle) -> Self {
        Self {
            hub: Arc::new(Hub::new(DeviceType::Laptop, Os::Windows, Arc::new(ToUi(app)))),
            announcer: Mutex::default(),
            heard: Mutex::default(),
            looking: Mutex::default(),
            shared: Mutex::default(),
        }
    }

    /// `args` as TerraLink was started with, now or by a second start: files may come with them.
    pub fn take_args(&self, app: &AppHandle, args: &[String]) {
        if let Some(at) = args.iter().position(|a| a == SHARE_ARG) {
            lock(&self.shared).extend_from_slice(&args[at + 1..]);
            let _ = app.emit("quick-share-files", ());
        }
    }

    fn devices(&self, l: &Looking) -> Vec<Device> {
        let seen = l.found.iter().filter_map(|(name, (txt, _))| self.hub.nearby(name, txt));
        let mut all: Vec<_> = seen.map(|n| Device::new(n, false)).collect();
        for n in l.near.iter().flat_map(near::Finder::devices) {
            if !all.iter().any(|d| d.id == n.id) {
                all.push(Device::new(n, true));
            }
        }
        all.sort_by_cached_key(|d| (d.name.to_lowercase(), d.id.clone()));
        all
    }

    fn found(&self, app: &AppHandle, round: u64, f: Found) {
        let mut l = lock(&self.looking);
        if l.round != round {
            return;
        }
        match f {
            Found::Device { service_name, txt, addrs } => l.found.insert(service_name, (txt, addrs)),
            Found::Gone { service_name } => l.found.remove(&service_name),
        };
        let _ = app.emit("quick-share-devices", self.devices(&l));
    }

    /// Bluetooth hears other devices than before.
    fn near_changed(&self, app: &AppHandle, round: u64) {
        let l = lock(&self.looking);
        if l.round == round {
            let _ = app.emit("quick-share-devices", self.devices(&l));
        }
    }

    /// While a transfer uses the radio.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn pause_search(&self, on: bool) {
        if let Some(n) = &lock(&self.looking).near {
            n.pause(on);
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn accept_bluetooth<N: Network + 'static>(&self, link: Link, network: impl FnOnce() -> Arc<N>) {
        self.hub.accept_bluetooth(link, network());
    }

    /// Lets others find this PC by Bluetooth, as far as it can. In the background, because it takes
    /// some seconds. Not finding out is fine: the shared Wi-Fi still works.
    fn be_heard(&self, app: &AppHandle) {
        let round = {
            let mut h = lock(&self.heard);
            h.round += 1;
            h.host = None;
            h.round
        };
        let app = app.clone();
        std::thread::spawn(move || {
            let qs = app.state::<QuickShare>();
            let Some(host) = qs.hub.bluetooth_advert(0).ok().and_then(|a| near::Host::start(&app, &a)) else { return };
            let mut h = lock(&qs.heard);
            if h.round == round {
                h.host = Some(host);
            }
        });
    }

    fn hush(&self, end: bool) {
        let mut h = lock(&self.heard);
        h.round += 1;
        if end {
            h.host = None;
        } else if let Some(host) = &h.host {
            host.hide();
        }
    }

    /// When the app quits.
    pub fn stop(&self) {
        // Says goodbye on the network, so other devices don't keep showing this PC.
        *lock(&self.announcer) = None;
        {
            let mut l = lock(&self.looking);
            (l.browser, l.near) = (None, None);
        }
        self.hub.shut_down();
        self.hush(true);
        forget_pictures();
    }
}

// ---- Commands. All run off the main thread, because some of them wait for the network. ----

/// This PC's name, until another is chosen for Quick Share.
#[tauri::command(async)]
pub fn quick_share_default_name() -> String {
    imp::pc_name().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "Windows PC".into())
}

/// Becomes visible under this name, or changes the name.
#[tauri::command(async)]
pub fn quick_share_receive(app: AppHandle, qs: State<QuickShare>, name: String) -> Res<()> {
    let folder = app.path().download_dir().map_err(|_| "The Downloads folder can't be found.")?;
    let mut announcer = lock(&qs.announcer);
    *announcer = None;
    let a = qs.hub.start_receiving(&name, Arc::new(Folder::new(folder))).map_err(words(false))?;
    match Announcer::start(&a.service_name, &a.txt, a.port) {
        Ok(started) => *announcer = Some(started),
        Err(e) => {
            qs.hub.stop_receiving();
            return Err(words(false)(e));
        }
    }
    qs.be_heard(&app);
    Ok(())
}

/// Not visible any more, but files that are on their way still arrive.
#[tauri::command(async)]
pub fn quick_share_hide(qs: State<QuickShare>) {
    *lock(&qs.announcer) = None;
    qs.hush(false);
}

#[tauri::command(async)]
pub fn quick_share_stop(qs: State<QuickShare>) {
    qs.hub.stop_receiving();
    *lock(&qs.announcer) = None;
    qs.hush(true);
}

#[tauri::command(async)]
pub fn quick_share_answer(qs: State<QuickShare>, id: u64, accept: bool) {
    qs.hub.answer(id, accept);
}

#[tauri::command(async)]
pub fn quick_share_cancel(qs: State<QuickShare>, id: u64) {
    qs.hub.cancel(id);
}

/// None when the person closes the window without choosing.
#[tauri::command(async)]
pub fn quick_share_pick(app: AppHandle, window: WebviewWindow) -> Vec<Picked> {
    let chosen = app.dialog().file().set_parent(&window).set_title("Choose files to send").blocking_pick_files();
    chosen
        .unwrap_or_default()
        .into_iter()
        .filter_map(|f| describe(&f.into_path().ok()?))
        .collect()
}

/// None for a folder, or a file that isn't there.
fn describe(p: &Path) -> Option<Picked> {
    let m = p.metadata().ok().filter(|m| m.is_file())?;
    let name = p.file_name()?.to_string_lossy().into_owned();
    Some(Picked { path: p.to_str()?.into(), name, size: m.len() })
}

/// Names and sizes of files that were dropped, shared or sent before. Leaves out what isn't a file.
#[tauri::command(async)]
pub fn quick_share_describe(paths: Vec<String>) -> Vec<Picked> {
    paths.iter().filter_map(|p| describe(Path::new(p))).collect()
}

/// What was copied. A picture becomes a file. `left_out`: how many weren't files, such as folders.
#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Copied {
    files: Vec<Picked>,
    text: String,
    left_out: usize,
}

/// Reads what was copied, only when the person asks for it. `picture`: the name for a picture.
#[tauri::command(async)]
pub fn quick_share_clipboard(picture: String) -> Copied {
    let c = imp::clipboard();
    if !c.paths.is_empty() {
        let files: Vec<_> = c.paths.iter().filter_map(|p| describe(p)).collect();
        return Copied { left_out: c.paths.len() - files.len(), files, ..Default::default() };
    }
    // Documents often come as text and a picture of it, and pictures from web pages with their
    // address: then the text, or the picture, is what was meant.
    if c.text.trim().is_empty() || TextInfo::of(&c.text).link {
        if let Some(file) = c.picture.and_then(|p| save_picture(&picture, &p)) {
            return Copied { files: vec![file], ..Default::default() };
        }
    }
    Copied { text: c.text, ..Default::default() }
}

struct Clipboard {
    paths: Vec<PathBuf>,
    text: String,
    /// As a PNG file.
    picture: Option<Vec<u8>>,
}

/// Copied pictures, until the app quits, so that they can be sent again.
fn pictures() -> PathBuf {
    crate::system::data_dir().join("copied-pictures")
}

fn save_picture(name: &str, png: &[u8]) -> Option<Picked> {
    let folder = pictures();
    std::fs::create_dir_all(&folder).ok()?;
    let file = folder.join(Path::new(name).file_name()?);
    std::fs::write(&file, png).ok()?;
    describe(&file)
}

/// When the app starts, in case it didn't quit normally, and when it quits.
pub fn forget_pictures() {
    let _ = std::fs::remove_dir_all(pictures());
}

/// A copied bitmap as a .bmp file, which only lacks the file header. None if it makes no sense.
#[cfg_attr(not(windows), allow(dead_code))]
fn bmp_file(dib: &[u8]) -> Option<Vec<u8>> {
    let u32_at = |at: usize| Some(u32::from_le_bytes(dib.get(at..at + 4)?.try_into().ok()?));
    let header = u32_at(0)?;
    if header < 40 {
        return None;
    }
    let bits = u16::from_le_bytes(dib.get(14..16)?.try_into().ok()?);
    let (packing, colours) = (u32_at(16)?, u32_at(32)?);
    // Between the header and the squares: colour masks, only with the shortest header, then a palette.
    let masks = match packing {
        3 if header == 40 => 12,
        6 if header == 40 => 16,
        _ => 0,
    };
    let palette = if colours == 0 && bits <= 8 { 1 << bits } else { colours };
    let start = 14u32.checked_add(header)?.checked_add(masks)?.checked_add(palette.checked_mul(4)?)?;
    let size = u32::try_from(dib.len()).ok()?.checked_add(14)?;
    if start >= size {
        return None;
    }
    let mut file = b"BM".to_vec();
    file.extend(size.to_le_bytes());
    file.extend([0; 4]);
    file.extend(start.to_le_bytes());
    file.extend(dib);
    Some(file)
}

/// What others may know of a text to send. Fails if it is too long.
#[tauri::command(async)]
pub fn quick_share_about(text: String) -> Res<TextAbout> {
    if text.len() > MAX_TEXT_BYTES {
        return Err("The text is too long. Send it as a file instead.".into());
    }
    Ok(TextInfo::of(&text).into())
}

/// Files from Explorer's "Send to" menu, once.
#[tauri::command(async)]
pub fn quick_share_shared(qs: State<QuickShare>) -> Vec<String> {
    std::mem::take(&mut *lock(&qs.shared))
}

/// Starts looking for devices. They come as "quick-share-devices" events.
#[tauri::command(async)]
pub fn quick_share_look(app: AppHandle, qs: State<QuickShare>) -> Res<()> {
    let mut l = lock(&qs.looking);
    l.round += 1;
    l.found.clear();
    let round = l.round;
    let to = app.clone();
    (l.browser, l.near) = (None, None);
    let hears = app.clone();
    l.near = near::Finder::start(qs.hub.clone(), move || hears.state::<QuickShare>().near_changed(&hears, round));
    l.browser = Some(Browser::start(move |f| to.state::<QuickShare>().found(&to, round, f)).map_err(words(true))?);
    Ok(())
}

/// Stops looking and forgets the code.
#[tauri::command(async)]
pub fn quick_share_look_away(qs: State<QuickShare>) {
    let mut l = lock(&qs.looking);
    l.round += 1;
    l.found.clear();
    (l.browser, l.near) = (None, None);
    qs.hub.forget_code();
}

/// A new QR code as rows of squares, true for dark. Replaces the last one.
#[tauri::command(async)]
pub fn quick_share_code(app: AppHandle, qs: State<QuickShare>) -> Res<Vec<Vec<bool>>> {
    let squares = qs.hub.new_code().map_err(words(true))?;
    // A device that scanned the last code counts as any other again.
    let l = lock(&qs.looking);
    let _ = app.emit("quick-share-devices", qs.devices(&l));
    Ok(squares)
}

/// What sending this much to a device that only Bluetooth found needs of this PC's Wi-Fi.
#[tauri::command(async)]
pub fn quick_share_wifi_need(total: u64) -> WifiNeed {
    wifi_need(quickshare::moves_to_wifi(total))
}

/// Sends the text if there is one, or else the files. Returns the id that comes with the "quick-share" events.
#[tauri::command(async)]
pub fn quick_share_send(
    app: AppHandle,
    qs: State<QuickShare>,
    name: String,
    device: String,
    paths: Vec<String>,
    text: Option<String>,
) -> Res<u64> {
    let what: Content = match text {
        Some(t) => t.into(),
        None => paths.iter().map(|p| OutFile::open(p.as_ref())).collect::<Result<Vec<_>, _>>().map_err(words(true))?.into(),
    };
    let l = lock(&qs.looking);
    let found = l.found.iter().find_map(|(service, (txt, addrs))| {
        let n = qs.hub.nearby(service, txt).filter(|n| n.id == device)?;
        Some((addrs.iter().map(SocketAddr::to_string).collect::<Vec<_>>(), n.scanned))
    });
    // Only by Bluetooth if there is no other way: leaving the Wi-Fi was asked for that case alone.
    let Some((to, scanned)) = found else {
        let near = l.near.as_ref().and_then(|n| {
            let scanned = n.devices().into_iter().any(|d| d.id == device && d.scanned);
            Some((n.address(&device)?, scanned))
        });
        // It pauses the search, which needs this.
        drop(l);
        let way = near.and_then(|(at, scanned)| Some((near::way(&app, at)?, scanned)));
        let (way, scanned) = way.ok_or(Error::Unreachable).map_err(words(true))?;
        return qs.hub.send(&name, vec![], Some(way), what, scanned).map_err(words(true));
    };
    drop(l);
    qs.hub.send(&name, to, None, what, scanned).map_err(words(true))
}

/// Shows received files in their folder. False if none of them is there any more.
#[tauri::command(async)]
pub fn quick_share_show(places: Vec<String>) -> bool {
    let Some(first) = places.iter().map(PathBuf::from).find(|p| p.exists()) else { return false };
    imp::show_in_folder(&first);
    true
}

/// Opens a received file in its app. False if it is gone or no app opens it.
#[tauri::command(async)]
pub fn quick_share_open(place: String) -> bool {
    Path::new(&place).is_file() && crate::system::open(&place).is_ok()
}

/// Keeps the PC from going to sleep. Windows counts the requests, so each `true` needs its `false`.
pub fn stay_awake(on: bool) {
    imp::stay_awake(on);
}

/// Keeps the PC from going to sleep while it is visible or busy.
#[tauri::command(async)]
pub fn quick_share_awake(on: bool) {
    imp::stay_awake(on);
}

/// `request`: the id of a question, which adds Accept and Decline.
#[tauri::command]
pub fn quick_share_notify(app: AppHandle, title: String, body: String, request: Option<u64>) {
    crate::toast::quick_share(&app, &title, &body, request);
}

/// Adds TerraLink to Explorer's "Send to" menu, once for each place the app is run from, so that
/// an entry the person deletes stays away.
pub fn add_to_send_menu() {
    // Not on the main thread: it uses the disk.
    #[cfg(windows)]
    std::thread::spawn(|| {
        let Ok(exe) = std::env::current_exe() else { return };
        let note = crate::system::data_dir().join("send-menu.txt");
        let exe_text = exe.to_string_lossy();
        if cfg!(debug_assertions) || std::fs::read_to_string(&note).is_ok_and(|t| t == exe_text) {
            return;
        }
        if imp::add_to_send_menu(&exe).is_ok() {
            let _ = std::fs::create_dir_all(crate::system::data_dir());
            let _ = std::fs::write(&note, exe_text.as_bytes());
        }
    });
}

#[tauri::command]
pub fn quick_share_clear_notification(app: AppHandle) {
    crate::toast::clear_quick_share(&app);
}

#[cfg(not(windows))]
mod imp {
    pub fn pc_name() -> Option<String> {
        Some("Windows PC (development)".into())
    }
    pub fn show_in_folder(path: &std::path::Path) {
        let _ = std::process::Command::new("open").arg("-R").arg(path).status();
    }
    pub fn stay_awake(_on: bool) {}
    pub fn clipboard() -> super::Clipboard {
        let text = std::process::Command::new("pbpaste").output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        super::Clipboard { paths: vec![], text: text.unwrap_or_default(), picture: None }
    }
}

#[cfg(windows)]
mod imp {
    use super::Clipboard;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;
    use windows::core::{w, Interface, HSTRING, PWSTR};
    use windows::Graphics::Imaging::{BitmapDecoder, BitmapEncoder};
    use windows::Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream};
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW};
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
    use windows::Win32::System::Power::{
        PowerClearRequest, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
    };
    use windows::Win32::System::Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0};
    use windows::Win32::UI::Shell::{
        DragQueryFileW, FOLDERID_SendTo, IShellLinkW, SHGetKnownFolderPath, ShellLink, HDROP, KF_FLAG_DEFAULT,
    };
    use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};

    /// Call it on a thread of its own: it sets up COM there.
    pub fn add_to_send_menu(exe: &Path) -> windows::core::Result<()> {
        // SAFETY: COM is started and stopped on this thread, around everything that uses it.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let done = save_shortcut(exe);
            CoUninitialize();
            done
        }
    }

    /// # Safety
    /// COM must be running on this thread.
    unsafe fn save_shortcut(exe: &Path) -> windows::core::Result<()> {
        let folder = SHGetKnownFolderPath(&FOLDERID_SendTo, KF_FLAG_DEFAULT, None)?;
        let place = folder.to_string();
        CoTaskMemFree(Some(folder.0 as *const _));
        let place = Path::new(&place?).join("TerraLink Quick Share.lnk");
        let exe = HSTRING::from(exe);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&exe)?;
        link.SetArguments(&HSTRING::from(super::SHARE_ARG))?;
        link.SetDescription(w!("Send files to a nearby phone or computer"))?;
        link.SetIconLocation(&exe, 0)?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(place.as_path()), true)
    }

    /// As in Windows Settings: %COMPUTERNAME% is in capitals and cut to 15 letters.
    pub fn pc_name() -> Option<String> {
        RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters")
            .and_then(|k| k.get_value("NV Hostname"))
            .ok()
            .or_else(|| std::env::var("COMPUTERNAME").ok())
    }

    pub fn clipboard() -> Clipboard {
        let mut all = Clipboard { paths: vec![], text: String::new(), picture: None };
        // Another program may have it open just now.
        // SAFETY: closed below, on the same thread.
        let opened = (0..10).any(|_| {
            unsafe { OpenClipboard(None) }.is_ok() || {
                std::thread::sleep(std::time::Duration::from_millis(20));
                false
            }
        });
        if !opened {
            return all;
        }
        let mut bitmap = None;
        // SAFETY: the clipboard is open, and what it gives is only used until it is closed.
        unsafe {
            if let Ok(h) = GetClipboardData(CF_HDROP.0 as u32) {
                all.paths = paths(HDROP(h.0));
            }
            if all.paths.is_empty() {
                // Text and bitmaps end where they say, not with the memory they are in.
                if let Some(b) = bytes(CF_UNICODETEXT.0 as u32) {
                    let wide: Vec<u16> =
                        b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
                    // Windows ends lines with two characters.
                    all.text = String::from_utf16_lossy(&wide).replace("\r\n", "\n");
                }
                // Browsers, Office and the Snipping Tool also give the file as it is.
                all.picture = bytes(RegisterClipboardFormatW(w!("PNG"))).filter(|b| b.starts_with(b"\x89PNG"));
                if all.picture.is_none() {
                    bitmap = bytes(CF_DIB.0 as u32);
                }
            }
            let _ = CloseClipboard();
        }
        if let Some(bmp) = bitmap.and_then(|b| super::bmp_file(&b)) {
            all.picture = to_png(&bmp).ok();
        }
        all
    }

    /// # Safety
    /// The clipboard must be open.
    unsafe fn bytes(format: u32) -> Option<Vec<u8>> {
        let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
        let start = GlobalLock(memory) as *const u8;
        if start.is_null() {
            return None;
        }
        let copy = std::slice::from_raw_parts(start, GlobalSize(memory)).to_vec();
        let _ = GlobalUnlock(memory);
        Some(copy)
    }

    /// # Safety
    /// The clipboard must be open.
    unsafe fn paths(drop: HDROP) -> Vec<PathBuf> {
        (0..DragQueryFileW(drop, u32::MAX, None))
            .map(|i| {
                let mut name = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                let length = DragQueryFileW(drop, i, Some(&mut name)) as usize;
                PathBuf::from(OsString::from_wide(&name[..length]))
            })
            .collect()
    }

    /// With Windows' own picture code, which knows every kind of bitmap.
    fn to_png(bmp: &[u8]) -> windows::core::Result<Vec<u8>> {
        let from = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&from)?;
        writer.WriteBytes(bmp)?;
        writer.StoreAsync()?.get()?;
        writer.DetachStream()?;
        from.Seek(0)?;
        let picture = BitmapDecoder::CreateAsync(&from)?.get()?.GetSoftwareBitmapAsync()?.get()?;
        let to = InMemoryRandomAccessStream::new()?;
        let encoder = BitmapEncoder::CreateAsync(BitmapEncoder::PngEncoderId()?, &to)?.get()?;
        encoder.SetSoftwareBitmap(&picture)?;
        encoder.FlushAsync()?.get()?;
        let reader = DataReader::CreateDataReader(&to.GetInputStreamAt(0)?)?;
        let size = to.Size()? as u32;
        reader.LoadAsync(size)?.get()?;
        let mut png = vec![0; size as usize];
        reader.ReadBytes(&mut png)?;
        Ok(png)
    }

    pub fn show_in_folder(path: &Path) {
        // Explorer has its own rules for quotes. A file name can't contain one.
        let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
    }

    pub fn stay_awake(on: bool) {
        // One request for as long as the app runs. The handle as a number, to keep it in a static.
        static REQUEST: OnceLock<Option<usize>> = OnceLock::new();
        let request = REQUEST.get_or_init(|| {
            let mut why: Vec<u16> = "Quick Share or an active SOS\0".encode_utf16().collect();
            let reason = REASON_CONTEXT {
                Version: 0, // POWER_REQUEST_CONTEXT_VERSION
                Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
                Reason: REASON_CONTEXT_0 { SimpleReasonString: PWSTR(why.as_mut_ptr()) },
            };
            // SAFETY: `reason` and its text live until the call returns, which copies them.
            unsafe { PowerCreateRequest(&reason) }.ok().map(|h| h.0 as usize)
        });
        let Some(h) = request.map(|h| HANDLE(h as *mut _)) else { return };
        // SAFETY: the handle is never closed. Clearing a request that isn't set only fails.
        unsafe {
            let _ = if on {
                PowerSetRequest(h, PowerRequestSystemRequired)
            } else {
                PowerClearRequest(h, PowerRequestSystemRequired)
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::bmp_file;

    /// A header of this length, then `rest` bytes.
    fn dib(header: u32, bits: u16, packing: u32, colours: u32, rest: usize) -> Vec<u8> {
        let mut d = vec![0; header as usize + rest];
        d[..4].copy_from_slice(&header.to_le_bytes());
        d[14..16].copy_from_slice(&bits.to_le_bytes());
        d[16..20].copy_from_slice(&packing.to_le_bytes());
        d[32..36].copy_from_slice(&colours.to_le_bytes());
        d
    }

    #[test]
    fn copied_bitmaps_become_files() {
        let start = |d: &[u8]| bmp_file(d).map(|f| u32::from_le_bytes(f[10..14].try_into().unwrap()));
        assert_eq!(start(&dib(40, 32, 0, 0, 400)), Some(54));
        assert_eq!(start(&dib(40, 32, 3, 0, 400)), Some(66), "colour masks after the header");
        assert_eq!(start(&dib(124, 32, 3, 0, 400)), Some(138), "colour masks inside it");
        assert_eq!(start(&dib(40, 8, 0, 0, 1100)), Some(54 + 1024), "a full palette");
        assert_eq!(start(&dib(40, 4, 0, 3, 400)), Some(54 + 12), "a short one");
        let d = dib(40, 24, 0, 0, 12);
        let f = bmp_file(&d).unwrap();
        assert_eq!((&f[..2], &f[14..]), (&b"BM"[..], &d[..]));
        assert_eq!(f[2..6], (f.len() as u32).to_le_bytes());
    }

    #[test]
    fn broken_bitmaps_are_refused() {
        for d in [vec![], vec![40, 0, 0], dib(40, 24, 0, 0, 0), dib(40, 24, 0, u32::MAX, 400), dib(40, 8, 0, 0, 400)] {
            assert_eq!(bmp_file(&d), None);
        }
        let mut short = dib(40, 24, 0, 0, 12);
        short[0] = 12;
        assert_eq!(bmp_file(&short), None);
    }
}
