//! What the core needs to know about this PC, and when it changes: the network (from Windows'
//! IP change notices, with a 60 s safety check), battery and sound. Also device details, the
//! system accent colour, the data folder and opening links.

use serde::Serialize;
use std::path::PathBuf;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use terralink_core::SoundMode;

#[derive(Serialize, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Connectivity {
    /// "Wi-Fi", "Ethernet", "Mobile hotspot · host", "Wi-Fi Direct", "Hotspot", "Offline" …
    pub mode: String,
    pub address: Option<String>,
}

pub struct DeviceInfo {
    pub brand: String,
    pub model: String,
    pub os_version: String,
}

/// `%LOCALAPPDATA%\TerraLink` (`TERRALINK_DATA` overrides it, e.g. for a development copy).
pub fn data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("TERRALINK_DATA") {
        return PathBuf::from(d);
    }
    #[cfg(windows)]
    {
        let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
        PathBuf::from(base).join("TerraLink")
    }
    #[cfg(not(windows))]
    {
        // Development runs on other systems keep away from the native app's data.
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        PathBuf::from(home).join(".terralink-windows-dev")
    }
}

// ---- Change monitor ----

static WAKE: OnceLock<Sender<()>> = OnceLock::new();
/// The network, battery and sound last reported to the core (None = report again).
static REPORTED: Mutex<Option<Reported>> = Mutex::new(None);

#[derive(PartialEq, Clone)]
struct Reported {
    net: Connectivity,
    battery: (u8, bool),
    sound: (SoundMode, u8),
}

/// The core just started: report everything afresh.
pub fn node_started(app: &AppHandle) {
    *REPORTED.lock().unwrap() = None;
    refresh(app);
}

pub fn start(app: AppHandle) {
    let (tx, rx) = channel::<()>();
    let _ = WAKE.set(tx);
    watch_network();
    std::thread::Builder::new()
        .name("terralink-system".into())
        .spawn(move || {
            #[cfg(windows)]
            win::com_init();
            loop {
                match rx.recv_timeout(Duration::from_secs(15)) {
                    // Interfaces settle over a moment after a change: wait, then take them all at once.
                    Ok(()) => {
                        std::thread::sleep(Duration::from_millis(500));
                        while rx.try_recv().is_ok() {}
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                // Battery and sound are polled every 15 s, which also re-checks the network in case
                // a change notice was missed; network changes otherwise arrive by notice.
                refresh(&app);
            }
        })
        .expect("system monitor thread");
}

/// Looks at the network, battery and sound again soon.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn wake() {
    if let Some(tx) = WAKE.get() {
        let _ = tx.send(());
    }
}

fn refresh(app: &AppHandle) {
    let now = Reported { net: connectivity(), battery: battery(), sound: sound() };
    let mut last = REPORTED.lock().unwrap();
    let previous = last.clone();
    if previous.as_ref().map(|p| &p.net) != Some(&now.net) {
        let _ = app.emit("connectivity", now.net.clone());
    }
    // Before the node runs these calls do nothing, so keep reporting until it does.
    if terralink_core::local_identity().is_none() {
        *last = None;
        return;
    }
    if previous.as_ref().map(|p| &p.net) != Some(&now.net) {
        // Mode or address: either change makes the core beacon fast for a while.
        terralink_core::set_network_mode(now.net.mode.clone());
        // The Bluetooth beacon carries this PC's address.
        crate::ble::update(now.net.address.clone());
    }
    if previous.as_ref().map(|p| p.battery) != Some(now.battery) {
        terralink_core::set_battery_status(now.battery.0, now.battery.1);
    }
    if previous.as_ref().map(|p| p.sound) != Some(now.sound) {
        terralink_core::set_sound_status(now.sound.0, now.sound.1);
    }
    *last = Some(now);
}

/// Picks the label for this PC's network from its interfaces: (name, IPv4, Wi-Fi?, Ethernet?).
fn classify(ifs: &[(String, String, bool, bool)]) -> Connectivity {
    let virtual_names = ["vethernet", "hyper-v", "virtualbox", "vmware", "wsl", "loopback", "bluetooth", "tailscale", "zerotier", "wireguard", "tap-", "docker"];
    let ifs: Vec<_> = ifs
        .iter()
        .filter(|(name, ip, ..)| {
            let n = name.to_lowercase();
            !ip.starts_with("127.") && !ip.starts_with("169.254.") && !virtual_names.iter().any(|v| n.contains(v))
        })
        .collect();
    let with = |p: &str| ifs.iter().find(|(_, ip, ..)| ip.starts_with(p));
    let make = |mode: &str, ip: &str| Connectivity { mode: mode.into(), address: Some(ip.into()) };
    if let Some((_, ip, ..)) = with("192.168.49.") {
        return make("Wi-Fi Direct", ip);
    }
    // Windows' Mobile hotspot: devices joined to it find this PC at 192.168.137.1.
    if let Some((_, ip, ..)) = ifs.iter().find(|(_, ip, ..)| ip == "192.168.137.1") {
        return make("Mobile hotspot · host", ip);
    }
    if let Some((_, ip, ..)) = with("172.20.10.").or_else(|| with("192.168.43.")).or_else(|| with("10.42.0.")) {
        return make("Hotspot", ip);
    }
    if let Some((_, ip, ..)) = ifs.iter().find(|(_, _, wifi, _)| *wifi) {
        return make("Wi-Fi", ip);
    }
    if let Some((_, ip, ..)) = ifs.iter().find(|(_, _, _, eth)| *eth) {
        return make("Ethernet", ip);
    }
    if let Some((_, ip, ..)) = ifs.first() {
        return make("Local LAN", ip);
    }
    Connectivity { mode: "Offline".into(), address: None }
}

pub fn connectivity() -> Connectivity {
    let mut now = classify(&interfaces());
    if now.address.is_none() && crate::ble::state().links {
        // As the phone and Mac call it.
        now.mode = "Bluetooth only".into();
    }
    now
}

#[cfg(not(windows))]
fn interfaces() -> Vec<(String, String, bool, bool)> {
    terralink_core::network_interfaces()
        .into_iter()
        .filter(|i| !i.name.starts_with("utun") && !i.name.starts_with("bridge"))
        .map(|i| {
            let wifi = i.name == "en0";
            (i.name, i.ip_address, wifi, false)
        })
        .collect()
}

#[cfg(windows)]
fn interfaces() -> Vec<(String, String, bool, bool)> {
    win::adapters()
}

#[cfg(not(windows))]
fn watch_network() {
    // Development builds elsewhere: the 15 s refresh is enough.
}

#[cfg(windows)]
fn watch_network() {
    win::notify_ip_changes(wake);
}

#[cfg(not(windows))]
fn battery() -> (u8, bool) {
    (255, false)
}

#[cfg(windows)]
fn battery() -> (u8, bool) {
    win::battery()
}

#[cfg(not(windows))]
fn sound() -> (SoundMode, u8) {
    (SoundMode::Unknown, 255)
}

#[cfg(windows)]
fn sound() -> (SoundMode, u8) {
    win::sound()
}

#[cfg(not(windows))]
pub fn device_info() -> DeviceInfo {
    DeviceInfo { brand: String::new(), model: "Development build".into(), os_version: std::env::consts::OS.into() }
}

#[cfg(windows)]
pub fn device_info() -> DeviceInfo {
    win::device_info()
}

/// The system accent colour and its lighter and darker shades, as `#rrggbb`.
#[cfg(not(windows))]
pub fn accent_color() -> Option<String> {
    None
}

#[cfg(windows)]
pub fn accent_color() -> Option<String> {
    win::accent_color()
}

#[cfg(not(windows))]
pub fn open(url: &str) -> std::io::Result<()> {
    std::process::Command::new("open").arg(url).spawn().map(|_| ())
}

#[cfg(windows)]
pub fn open(url: &str) -> std::io::Result<()> {
    win::open(url)
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::{HANDLE, ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
    use windows::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, NotifyIpInterfaceChange, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH, MIB_IPINTERFACE_ROW, MIB_NOTIFICATION_TYPE,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{AF_INET, AF_UNSPEC, SOCKADDR_IN};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use winreg::enums::HKEY_LOCAL_MACHINE;
    use winreg::RegKey;

    const IF_TYPE_ETHERNET: u32 = 6;
    const IF_TYPE_WIFI: u32 = 71;

    pub fn com_init() {
        // SAFETY: called once at the start of the monitor thread.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    pub fn adapters() -> Vec<(String, String, bool, bool)> {
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size: u32 = 16 * 1024;
        let mut buf: Vec<u64> = Vec::new();
        // SAFETY: the buffer is sized as GetAdaptersAddresses asks and 8-byte aligned (u64s).
        unsafe {
            for _ in 0..3 {
                buf = vec![0u64; (size as usize).div_ceil(8)];
                let r = GetAdaptersAddresses(
                    AF_INET.0 as u32,
                    flags,
                    None,
                    Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
                    &mut size,
                );
                if r == NO_ERROR.0 {
                    break;
                }
                if r != ERROR_BUFFER_OVERFLOW.0 {
                    return Vec::new();
                }
            }
            let mut out = Vec::new();
            let mut a = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
            while !a.is_null() {
                let ad = &*a;
                if ad.OperStatus == IfOperStatusUp {
                    let name = ad.FriendlyName.to_string().unwrap_or_default();
                    let desc = ad.Description.to_string().unwrap_or_default();
                    let label = format!("{name} {desc}");
                    let mut u = ad.FirstUnicastAddress;
                    while !u.is_null() {
                        let sa = (*u).Address.lpSockaddr;
                        if !sa.is_null() && (*sa).sa_family == AF_INET {
                            let sin = &*(sa as *const SOCKADDR_IN);
                            let b = sin.sin_addr.S_un.S_un_b;
                            let ip = format!("{}.{}.{}.{}", b.s_b1, b.s_b2, b.s_b3, b.s_b4);
                            out.push((label.clone(), ip, ad.IfType == IF_TYPE_WIFI, ad.IfType == IF_TYPE_ETHERNET));
                        }
                        u = (*u).Next;
                    }
                }
                a = ad.Next;
            }
            out
        }
    }

    static NOTIFY: OnceLock<fn()> = OnceLock::new();

    unsafe extern "system" fn on_change(_ctx: *const c_void, _row: *const MIB_IPINTERFACE_ROW, _kind: MIB_NOTIFICATION_TYPE) {
        if let Some(f) = NOTIFY.get() {
            f();
        }
    }

    pub fn notify_ip_changes(wake: fn()) {
        let _ = NOTIFY.set(wake);
        let mut handle = HANDLE::default();
        // SAFETY: the callback only reads a static; the registration lives for the process.
        unsafe {
            let _ = NotifyIpInterfaceChange(AF_UNSPEC, Some(on_change), None, false, &mut handle);
        }
    }

    pub fn battery() -> (u8, bool) {
        let mut s = SYSTEM_POWER_STATUS::default();
        // SAFETY: plain out-parameter.
        if unsafe { GetSystemPowerStatus(&mut s) }.is_err() {
            return (255, false);
        }
        // 128: no system battery (a desktop); 255: unknown.
        if s.BatteryFlag & 128 != 0 || s.BatteryFlag == 255 || s.BatteryLifePercent > 100 {
            return (255, false);
        }
        (s.BatteryLifePercent, s.BatteryFlag & 8 != 0)
    }

    pub fn sound() -> (SoundMode, u8) {
        // SAFETY: COM is initialised on this thread (com_init); interfaces are released on drop.
        unsafe {
            let read = || -> windows::core::Result<(f32, bool)> {
                let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let dev = e.GetDefaultAudioEndpoint(eRender, eConsole)?;
                let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None)?;
                Ok((vol.GetMasterVolumeLevelScalar()?, vol.GetMute()?.as_bool()))
            };
            match read() {
                Ok((level, muted)) => {
                    let pct = (level * 100.0).round().clamp(0.0, 100.0) as u8;
                    (if muted { SoundMode::Silent } else { SoundMode::Sound }, if muted { 0 } else { pct })
                }
                Err(_) => (SoundMode::Unknown, 255),
            }
        }
    }

    pub fn device_info() -> DeviceInfo {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let bios = hklm.open_subkey(r"HARDWARE\DESCRIPTION\System\BIOS").ok();
        let read = |k: &Option<RegKey>, n: &str| -> String {
            k.as_ref().and_then(|k| k.get_value::<String, _>(n).ok()).unwrap_or_default().trim().to_string()
        };
        let brand = read(&bios, "SystemManufacturer");
        let model = read(&bios, "SystemProductName");
        let nt = hklm.open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion").ok();
        let build: u32 = read(&nt, "CurrentBuild").parse().unwrap_or(0);
        let display = read(&nt, "DisplayVersion");
        let name = if build >= 22000 { "Windows 11" } else { "Windows 10" };
        let os_version = if display.is_empty() { name.to_string() } else { format!("{name} {display}") };
        // Placeholder strings some makers leave in the firmware.
        let clean = |s: String| if s.to_lowercase().contains("to be filled") || s.to_lowercase() == "system product name" { String::new() } else { s };
        DeviceInfo { brand: clean(brand), model: clean(model), os_version }
    }

    pub fn accent_color() -> Option<String> {
        use windows::UI::ViewManagement::{UIColorType, UISettings};
        let s = UISettings::new().ok()?;
        let hex = |t: UIColorType| s.GetColorValue(t).ok().map(|c| format!("#{:02x}{:02x}{:02x}", c.R, c.G, c.B));
        // Base, then the shades WinUI uses on light (Dark1) and dark (Light2) backgrounds.
        Some(format!(
            "{},{},{}",
            hex(UIColorType::Accent)?,
            hex(UIColorType::AccentDark1)?,
            hex(UIColorType::AccentLight2)?
        ))
    }

    pub fn open(url: &str) -> std::io::Result<()> {
        let r = unsafe {
            ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from(url), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL)
        };
        // ShellExecute reports success with a value above 32.
        if r.0 as usize > 32 {
            Ok(())
        } else {
            Err(std::io::Error::other("no app handles this link"))
        }
    }
}
