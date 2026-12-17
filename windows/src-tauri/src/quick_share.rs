//! Quick Share: files to and from any nearby device that has it. Separate from the core on purpose:
//! it knows no peers, contacts or chats. The `quickshare` crate does the transfers, as in the Mac
//! and Android apps; what is on screen is kept in `quickshare.svelte.ts`.

use quickshare::{Announcer, Browser, DeviceType, Error, Event, Events, Folder, Found, Hub, Os, OutFile};
use serde::Serialize;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

type Res<T> = Result<T, String>;

pub struct QuickShare {
    hub: Hub,
    announcer: Mutex<Option<Announcer>>,
    looking: Mutex<Looking>,
    /// Paths from Explorer's "Send to" menu, until the screen takes them.
    shared: Mutex<Vec<String>>,
}

/// What comes before the paths when Explorer's "Send to" menu starts TerraLink.
const SHARE_ARG: &str = "--share";

#[derive(Default)]
struct Looking {
    browser: Option<Browser>,
    /// Counts up with each browser, so that a late word from an earlier one is recognised.
    round: u64,
    /// Service name → its TXT value and addresses.
    found: HashMap<String, (String, Vec<SocketAddr>)>,
}

#[derive(Serialize, Clone)]
pub struct Device {
    id: String,
    name: String,
    kind: &'static str,
    /// It scanned our code: send to it without asking further.
    scanned: bool,
}

#[derive(Serialize, Clone)]
pub struct FileItem {
    name: String,
    size: u64,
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

#[derive(Serialize, Clone)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum UiEvent {
    Request { device: String, kind: &'static str, code: String, files: Vec<FileItem>, total: u64 },
    Code { code: String },
    Accepted,
    Progress { done: u64, bytes_per_sec: u64 },
    Saved { name: String, place: String },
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
            Event::Request { device, kind: k, code, files, total } => UiEvent::Request {
                device: device.filter(|d| !d.is_empty()).unwrap_or_else(|| "Unnamed device".into()),
                kind: kind(k),
                code,
                files: files.into_iter().map(|f| FileItem { name: f.name, size: f.size }).collect(),
                total,
            },
            Event::Code(code) => UiEvent::Code { code },
            Event::Accepted => UiEvent::Accepted,
            Event::Progress { done, bytes_per_sec, .. } => UiEvent::Progress { done, bytes_per_sec },
            Event::FileSaved { name, place } => UiEvent::Saved { name, place },
            Event::Finished => UiEvent::Finished,
            Event::Failed(e) => UiEvent::Failed { network: e.is_network(), why: e.explain(quickshare::is_sending(id)) },
        };
        let _ = self.0.emit("quick-share", Update { id, event });
    }
}

impl QuickShare {
    pub fn new(app: AppHandle) -> Self {
        Self {
            hub: Hub::new(DeviceType::Laptop, Os::Windows, Arc::new(ToUi(app))),
            announcer: Mutex::default(),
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
        let mut all: Vec<_> =
            seen.map(|n| Device { id: n.id, name: n.name, kind: kind(n.kind), scanned: n.scanned }).collect();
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

    /// When the app quits.
    pub fn stop(&self) {
        // Says goodbye on the network, so other devices don't keep showing this PC.
        *lock(&self.announcer) = None;
        lock(&self.looking).browser = None;
        self.hub.shut_down();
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
    Ok(())
}

/// Not visible any more, but files that are on their way still arrive.
#[tauri::command(async)]
pub fn quick_share_hide(qs: State<QuickShare>) {
    *lock(&qs.announcer) = None;
}

#[tauri::command(async)]
pub fn quick_share_stop(qs: State<QuickShare>) {
    qs.hub.stop_receiving();
    *lock(&qs.announcer) = None;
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
    l.browser = None;
    l.browser = Some(Browser::start(move |f| to.state::<QuickShare>().found(&to, round, f)).map_err(words(true))?);
    Ok(())
}

/// Stops looking and forgets the code.
#[tauri::command(async)]
pub fn quick_share_look_away(qs: State<QuickShare>) {
    let mut l = lock(&qs.looking);
    l.round += 1;
    l.found.clear();
    l.browser = None;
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

/// Returns the id that comes with the "quick-share" events.
#[tauri::command(async)]
pub fn quick_share_send(qs: State<QuickShare>, name: String, device: String, paths: Vec<String>) -> Res<u64> {
    let (to, scanned) = {
        let l = lock(&qs.looking);
        l.found
            .iter()
            .find_map(|(service, (txt, addrs))| {
                let n = qs.hub.nearby(service, txt).filter(|n| n.id == device)?;
                Some((addrs.iter().map(SocketAddr::to_string).collect(), n.scanned))
            })
            .ok_or(Error::Unreachable)
            .map_err(words(true))?
    };
    let files = paths.iter().map(|p| OutFile::open(p.as_ref())).collect::<Result<_, _>>().map_err(words(true))?;
    qs.hub.send(&name, to, None, files, scanned).map_err(words(true))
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
}

#[cfg(windows)]
mod imp {
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::sync::OnceLock;
    use windows::core::{w, Interface, HSTRING, PWSTR};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::Power::{
        PowerClearRequest, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
    };
    use windows::Win32::System::Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0};
    use windows::Win32::UI::Shell::{FOLDERID_SendTo, IShellLinkW, SHGetKnownFolderPath, ShellLink, KF_FLAG_DEFAULT};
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

    pub fn show_in_folder(path: &Path) {
        // Explorer has its own rules for quotes. A file name can't contain one.
        let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
    }

    pub fn stay_awake(on: bool) {
        // One request for as long as the app runs. The handle as a number, to keep it in a static.
        static REQUEST: OnceLock<Option<usize>> = OnceLock::new();
        let request = REQUEST.get_or_init(|| {
            let mut why: Vec<u16> = "Quick Share\0".encode_utf16().collect();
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
