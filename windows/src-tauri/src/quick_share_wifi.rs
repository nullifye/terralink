//! The temporary Wi-Fi network of a Quick Share transfer between devices that share none. Windows
//! makes one as a Wi-Fi Direct group that ordinary Wi-Fi devices can join, which keeps the PC's
//! own Wi-Fi connected. It joins one like any other network, and has to leave its own for that.

use quickshare::{Network, WifiNetwork};
use std::ffi::c_void;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{GUID, HSTRING, PCWSTR};
use windows::Devices::WiFiDirect::{
    WiFiDirectAdvertisementPublisher, WiFiDirectAdvertisementPublisherStatus, WiFiDirectConnectionListener,
    WiFiDirectConnectionRequestedEventArgs, WiFiDirectDevice,
};
use windows::Foundation::TypedEventHandler;
use windows::Security::Credentials::PasswordCredential;
use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, HANDLE};
use windows::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::NetworkManagement::WiFi::{
    dot11_BSS_type_infrastructure, dot11_phy_type_ofdm, dot11_phy_type_vht, wlan_connection_mode_profile, wlan_connection_mode_temporary_profile,
    dot11_radio_state_off, wlan_interface_state_connected, wlan_interface_state_disconnected,
    wlan_intf_opcode_current_connection, wlan_intf_opcode_radio_state,
    WlanCloseHandle, WlanConnect, WlanDisconnect, WlanEnumInterfaces, WlanFreeMemory, WlanGetInterfaceCapability,
    WlanGetNetworkBssList, WlanOpenHandle,
    WlanQueryInterface, WlanScan, DOT11_SSID, WLAN_BSS_ENTRY, WLAN_BSS_LIST, WLAN_CONNECTION_ATTRIBUTES, WLAN_CONNECTION_MODE,
    WLAN_CONNECTION_PARAMETERS, WLAN_INTERFACE_CAPABILITY, WLAN_INTERFACE_INFO_LIST, WLAN_INTERFACE_STATE, WLAN_RADIO_STATE,
};
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

/// `Network` allows 20 seconds.
const PATIENCE: Duration = Duration::from_secs(18);
/// Where PCs can join a network in any country, in MHz. Not everywhere: 12 and 13 of the 2.4 GHz
/// channels, and those that radar has priority on.
const CHANNELS: [i32; 11] = [2412, 2417, 2422, 2427, 2432, 2437, 2442, 2447, 2452, 2457, 2462];
const CHANNELS_5_GHZ: [i32; 8] = [5180, 5200, 5220, 5240, 5745, 5765, 5785, 5805];
/// What Windows gives itself on a network it makes.
const USUAL_GATEWAY: Ipv4Addr = Ipv4Addr::new(192, 168, 137, 1);

/// A network couldn't be joined because the Wi-Fi was switched off, and nobody was told yet.
static FOUND_OFF: AtomicBool = AtomicBool::new(false);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The network of one transfer.
pub struct Wifi {
    log: fn(String),
    closed: AtomicBool,
    made: Mutex<Option<Made>>,
    joined: Mutex<Option<Joined>>,
    /// Turned a network down already, for its channel.
    picky: AtomicBool,
    during: Mutex<Option<Box<dyn Send>>>,
}

struct Made {
    publisher: WiFiDirectAdvertisementPublisher,
    _listener: WiFiDirectConnectionListener,
    /// Without these, Windows drops devices after two minutes.
    _devices: Arc<Mutex<Vec<WiFiDirectDevice>>>,
}

struct Joined {
    /// The network to go back to.
    before: Option<HSTRING>,
}

impl Wifi {
    /// `during` is dropped when the transfer is over.
    pub fn new(log: fn(String), during: Box<dyn Send>) -> Arc<Self> {
        Arc::new(Self {
            log,
            closed: AtomicBool::new(false),
            made: Mutex::default(),
            joined: Mutex::default(),
            picky: AtomicBool::new(false),
            during: Mutex::new(Some(during)),
        })
    }

    fn over(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn host(&self) -> Result<WifiNetwork, String> {
        let random = format!("{:032x}", GUID::new().map_err(|e| e.to_string())?.to_u128());
        // The first group of letters says who makes it, as Wi-Fi Direct wants.
        let (ssid, password) = (format!("DIRECT-qs-{}", &random[..8]), random[8..16].to_string());
        let start = || -> windows::core::Result<Made> {
            let publisher = WiFiDirectAdvertisementPublisher::new()?;
            let listener = WiFiDirectConnectionListener::new()?;
            let devices = Arc::new(Mutex::new(Vec::new()));
            let (keep, log) = (devices.clone(), self.log);
            listener.ConnectionRequested(&TypedEventHandler::<_, WiFiDirectConnectionRequestedEventArgs>::new(
                move |_, args| {
                    let Some(args) = args.as_ref() else { return Ok(()) };
                    let request = args.GetConnectionRequest()?;
                    log("a device wants to join the network".into());
                    let keep = keep.clone();
                    thread::spawn(move || {
                        let accept = || WiFiDirectDevice::FromIdAsync(&request.DeviceInformation()?.Id()?)?.get();
                        match accept() {
                            Ok(d) => {
                                log("took the device into the network".into());
                                lock(&keep).push(d)
                            }
                            Err(e) => log(format!("taking a device into the network failed: {e}")),
                        }
                    });
                    Ok(())
                },
            ))?;
            let advert = publisher.Advertisement()?;
            advert.SetIsAutonomousGroupOwnerEnabled(true)?;
            let legacy = advert.LegacySettings()?;
            legacy.SetIsEnabled(true)?;
            legacy.SetSsid(&HSTRING::from(&ssid))?;
            let secret = PasswordCredential::new()?;
            secret.SetPassword(&HSTRING::from(&password))?;
            legacy.SetPassphrase(&secret)?;
            publisher.Start()?;
            Ok(Made { publisher, _listener: listener, _devices: devices })
        };
        let made = start().map_err(|e| format!("{e}"))?;
        let status = made.publisher.clone();
        *lock(&self.made) = Some(made);

        let until = Instant::now() + PATIENCE;
        while !self.over() && Instant::now() < until {
            match status.Status().map_err(|e| e.to_string())? {
                WiFiDirectAdvertisementPublisherStatus::Started => break,
                WiFiDirectAdvertisementPublisherStatus::Aborted => return Err("Windows refused".into()),
                _ => thread::sleep(Duration::from_millis(50)),
            }
        }
        // Its address may come a little later.
        let until = until.min(Instant::now() + Duration::from_secs(5));
        let gateway = loop {
            let own = addresses().into_iter().find(|a| a.name.contains("Wi-Fi Direct") && !a.ip.is_link_local());
            if let Some(a) = own {
                break a.ip;
            }
            if self.over() || Instant::now() > until {
                (self.log)(format!("the network has no address yet; assuming {USUAL_GATEWAY}. There are: {:?}", addresses()));
                break USUAL_GATEWAY;
            }
            thread::sleep(Duration::from_millis(100));
        };
        Ok(WifiNetwork { direct: true, ssid, password, frequency: 0, gateway })
    }

    fn enter(&self, n: &WifiNetwork, port: u16) -> Result<TcpStream, String> {
        let until = Instant::now() + PATIENCE;
        let wlan = Wlan::open()?;
        if !wlan.radio_on() {
            FOUND_OFF.store(true, Ordering::SeqCst);
            return Err("the Wi-Fi is switched off".into());
        }
        {
            let mut joined = lock(&self.joined);
            if joined.is_none() {
                let before = wlan.current().map_err(|e| (self.log)(format!("can't tell the present Wi-Fi: {e}"))).ok();
                *joined = Some(Joined { before });
            }
        }
        let inside = || addresses().into_iter().any(|a| a.ip.octets()[..3] == n.gateway.octets()[..3]);
        let mut tried: Option<Instant> = None;
        let (at, mut state, mut heard) = (Instant::now(), None, Vec::new());
        while !inside() {
            let (now, hears) = (wlan.state(), wlan.heard(&n.ssid));
            if now != state || hears != heard {
                (self.log)(format!("  after {:?}: {now:?}, heard it on {hears:?} MHz", at.elapsed()));
                (state, heard) = (now, hears);
            }
            if self.over() || Instant::now() > until {
                // Or Windows goes on trying, in the way of the next one.
                wlan.disconnect();
                return Err(format!("not connected in time; Wi-Fi is {:?}", wlan.state()));
            }
            // Until Windows has heard the network, connecting fails at once.
            let idle = tried.is_none_or(|t| {
                let waited = t.elapsed();
                waited > Duration::from_secs(2) && wlan.state() == Some(wlan_interface_state_disconnected)
                    || waited > Duration::from_secs(8)
            });
            if idle {
                tried = Some(Instant::now());
                wlan.scan(&n.ssid);
                if let Err(e) = wlan.connect(wlan_connection_mode_temporary_profile, &HSTRING::from(profile(n))) {
                    (self.log)(format!("joining: {e}"));
                }
            }
            thread::sleep(Duration::from_millis(100));
        }
        (self.log)("joined the network".into());
        let to = SocketAddr::from((n.gateway, port));
        loop {
            match TcpStream::connect_timeout(&to, Duration::from_secs(3)) {
                Ok(s) => return Ok(s),
                Err(e) if self.over() || Instant::now() > until => return Err(format!("the device doesn't answer: {e}")),
                Err(_) => thread::sleep(Duration::from_millis(200)),
            }
        }
    }
}

impl Network for Wifi {
    fn create(&self) -> Option<WifiNetwork> {
        let at = Instant::now();
        match self.host() {
            Ok(n) => {
                (self.log)(format!("made a network in {:?}, address {}", at.elapsed(), n.gateway));
                Some(n)
            }
            Err(e) => {
                (self.log)(format!("making a network failed: {e}"));
                None
            }
        }
    }

    fn join(&self, n: &WifiNetwork, port: u16) -> Option<TcpStream> {
        (self.log)(format!("offered a network: direct {}, {} MHz, address {}", n.direct, n.frequency, n.gateway));
        // Many PCs don't hear 12 and 13 of the 2.4 GHz channels. Phones that are told so at once make
        // another network, on a channel chosen anew.
        let odd = (2400..2500).contains(&n.frequency) && !CHANNELS.contains(&n.frequency);
        if odd && !self.picky.swap(true, Ordering::SeqCst) {
            (self.log)("turned it down, for its channel".into());
            return None;
        }
        let at = Instant::now();
        match self.enter(n, port) {
            Ok(s) => {
                (self.log)(format!("connected over Wi-Fi in {:?}", at.elapsed()));
                Some(s)
            }
            Err(e) => {
                (self.log)(format!("joining failed: {e}"));
                None
            }
        }
    }

    fn channels(&self) -> Vec<i32> {
        let mut all = CHANNELS.to_vec();
        if Wlan::open().map_or(true, |w| w.has_5_ghz()) {
            all.extend(CHANNELS_5_GHZ);
        }
        all
    }

    /// Phones reached no network that a PC made next to its own Wi-Fi. The other way works.
    fn prefers_joining(&self) -> bool {
        true
    }

    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Some(m) = lock(&self.made).take() {
            let stopped = m.publisher.Stop();
            (self.log)(format!("removed the network: {}", stopped.is_ok()));
        }
        if let Some(j) = lock(&self.joined).take() {
            // Without a name Windows goes back by itself, once the other device ends its network.
            let back = j.before.map(|before| {
                let w = Wlan::open()?;
                w.disconnect();
                w.connect(wlan_connection_mode_profile, &before)
            });
            (self.log)(format!("back to the Wi-Fi from before: {back:?}"));
        }
        drop(lock(&self.during).take());
    }
}

/// Whether this PC is on a Wi-Fi network, which it has to leave to join another.
pub fn on_wifi() -> bool {
    Wlan::open().is_ok_and(|w| w.state() == Some(wlan_interface_state_connected))
}

/// Whether this PC can join a network: None if it has no Wi-Fi, false if that is switched off.
pub fn radio_on() -> Option<bool> {
    Wlan::open().ok().map(|w| w.radio_on())
}

/// Whether a transfer failed because the Wi-Fi was switched off. Says so once.
pub fn failed_for_radio() -> bool {
    FOUND_OFF.swap(false, Ordering::SeqCst)
}

fn profile(n: &WifiNetwork) -> String {
    let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let (ssid, password) = (escape(&n.ssid), escape(&n.password));
    format!(
        r#"<?xml version="1.0"?>
<WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1">
<name>{ssid}</name>
<SSIDConfig><SSID><name>{ssid}</name></SSID></SSIDConfig>
<connectionType>ESS</connectionType>
<connectionMode>manual</connectionMode>
<MSM><security>
<authEncryption><authentication>WPA2PSK</authentication><encryption>AES</encryption><useOneX>false</useOneX></authEncryption>
<sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>{password}</keyMaterial></sharedKey>
</security></MSM>
</WLANProfile>"#
    )
}

fn name(ssid: &str) -> Option<DOT11_SSID> {
    let mut s = DOT11_SSID { uSSIDLength: ssid.len() as u32, ucSSID: [0; 32] };
    s.ucSSID.get_mut(..ssid.len())?.copy_from_slice(ssid.as_bytes());
    Some(s)
}

/// The PC's first Wi-Fi adapter.
struct Wlan {
    handle: HANDLE,
    id: GUID,
}

impl Wlan {
    fn open() -> Result<Self, String> {
        let (mut version, mut handle) = (0, HANDLE::default());
        // SAFETY: both pointers are valid for the call.
        let r = unsafe { WlanOpenHandle(2, None, &mut version, &mut handle) };
        if r != 0 {
            return Err(format!("no Wi-Fi service ({r})"));
        }
        let mut w = Self { handle, id: GUID::zeroed() };
        w.id = w.first(|id, _| id).ok_or("no Wi-Fi adapter")?;
        Ok(w)
    }

    fn first<T>(&self, read: impl Fn(GUID, WLAN_INTERFACE_STATE) -> T) -> Option<T> {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        // SAFETY: on success the list is valid, holds dwNumberOfItems items, and is freed once.
        unsafe {
            if WlanEnumInterfaces(self.handle, None, &mut list) != 0 || list.is_null() {
                return None;
            }
            let l = &*list;
            let found = (l.dwNumberOfItems > 0).then(|| read(l.InterfaceInfo[0].InterfaceGuid, l.InterfaceInfo[0].isState));
            WlanFreeMemory(list as *const c_void);
            found
        }
    }

    fn state(&self) -> Option<WLAN_INTERFACE_STATE> {
        self.first(|_, s| s)
    }

    /// The name under which Windows keeps the network it is on. Needs Location to be on.
    fn current(&self) -> Result<HSTRING, String> {
        if self.state() != Some(wlan_interface_state_connected) {
            return Err("not connected".into());
        }
        let (mut size, mut data) = (0u32, std::ptr::null_mut::<c_void>());
        // SAFETY: on success `data` is a WLAN_CONNECTION_ATTRIBUTES, freed once. The name in it
        // ends with a zero.
        unsafe {
            let op = wlan_intf_opcode_current_connection;
            let r = WlanQueryInterface(self.handle, &self.id, op, None, &mut size, &mut data, None);
            if r != 0 || data.is_null() {
                return Err(format!("Windows says {r}"));
            }
            let name = PCWSTR((*(data as *const WLAN_CONNECTION_ATTRIBUTES)).strProfileName.as_ptr()).to_hstring();
            WlanFreeMemory(data);
            Ok(name)
        }
    }

    /// False if the Wi-Fi is switched off, in Windows or by a switch on the PC.
    fn radio_on(&self) -> bool {
        let (mut size, mut data) = (0u32, std::ptr::null_mut::<c_void>());
        // SAFETY: on success `data` is a WLAN_RADIO_STATE, freed once.
        unsafe {
            let op = wlan_intf_opcode_radio_state;
            if WlanQueryInterface(self.handle, &self.id, op, None, &mut size, &mut data, None) != 0 || data.is_null() {
                return true;
            }
            let s = &*(data as *const WLAN_RADIO_STATE);
            let phys = s.PhyRadioState.iter().take(s.dwNumberOfPhys as usize);
            let all: Vec<_> = phys.map(|p| (p.dot11SoftwareRadioState, p.dot11HardwareRadioState)).collect();
            WlanFreeMemory(data);
            all.is_empty() || all.iter().any(|(soft, hard)| *soft != dot11_radio_state_off && *hard != dot11_radio_state_off)
        }
    }

    fn scan(&self, ssid: &str) {
        if let Some(s) = name(ssid) {
            // SAFETY: `s` lives through the call.
            unsafe { WlanScan(self.handle, &self.id, Some(&s), None, None) };
        }
    }

    /// Where Windows has heard this network lately, in MHz.
    fn heard(&self, ssid: &str) -> Vec<u32> {
        let Some(s) = name(ssid) else { return Vec::new() };
        let mut list: *mut WLAN_BSS_LIST = std::ptr::null_mut();
        // SAFETY: on success the list is valid, holds dwNumberOfItems items, and is freed once.
        unsafe {
            let infrastructure = dot11_BSS_type_infrastructure;
            let r = WlanGetNetworkBssList(self.handle, &self.id, Some(&s), infrastructure, true, None, &mut list);
            if r != 0 || list.is_null() {
                return Vec::new();
            }
            let first = std::ptr::addr_of!((*list).wlanBssEntries) as *const WLAN_BSS_ENTRY;
            let all = std::slice::from_raw_parts(first, (*list).dwNumberOfItems as usize);
            let found = all.iter().map(|b| b.ulChCenterFrequency / 1000).collect();
            WlanFreeMemory(list as *const c_void);
            found
        }
    }

    fn has_5_ghz(&self) -> bool {
        let mut data: *mut WLAN_INTERFACE_CAPABILITY = std::ptr::null_mut();
        // SAFETY: on success `data` is valid, and freed once.
        unsafe {
            if WlanGetInterfaceCapability(self.handle, &self.id, None, &mut data) != 0 || data.is_null() {
                return true;
            }
            let kinds = (*data).dot11PhyTypes;
            let n = (*data).dwNumberOfSupportedPhys as usize;
            WlanFreeMemory(data as *const c_void);
            kinds.iter().take(n).any(|k| [dot11_phy_type_ofdm, dot11_phy_type_vht].contains(k))
        }
    }

    fn connect(&self, mode: WLAN_CONNECTION_MODE, profile: &HSTRING) -> Result<(), String> {
        let p = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: mode,
            strProfile: PCWSTR(profile.as_ptr()),
            dot11BssType: dot11_BSS_type_infrastructure,
            ..Default::default()
        };
        // SAFETY: `p` and the text it points to live through the call.
        match unsafe { WlanConnect(self.handle, &self.id, &p, None) } {
            0 => Ok(()),
            e => Err(format!("Windows says {e}")),
        }
    }

    fn disconnect(&self) {
        // SAFETY: the handle is open.
        unsafe { WlanDisconnect(self.handle, &self.id, None) };
    }
}

impl Drop for Wlan {
    fn drop(&mut self) {
        // SAFETY: opened in `open`, closed once.
        unsafe { WlanCloseHandle(self.handle, None) };
    }
}

#[derive(Debug)]
struct Own {
    name: String,
    ip: Ipv4Addr,
}

/// This PC's IPv4 addresses, with the names of their adapters.
fn addresses() -> Vec<Own> {
    let mut size = 32 * 1024u32;
    for _ in 0..3 {
        // u64 for the alignment.
        let mut buf = vec![0u64; size as usize / 8 + 1];
        let first = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
        let flags = GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        // SAFETY: `first` has room for `size` bytes.
        let r = unsafe { GetAdaptersAddresses(AF_INET.0 as u32, flags, None, Some(first), &mut size) };
        if r == ERROR_BUFFER_OVERFLOW.0 {
            continue;
        }
        let mut all = Vec::new();
        let mut next = if r == 0 { first as *const IP_ADAPTER_ADDRESSES_LH } else { std::ptr::null() };
        // SAFETY: Windows filled in a list that lives in `buf`; asked for AF_INET only.
        unsafe {
            while let Some(a) = next.as_ref() {
                next = a.Next;
                let mut ip = a.FirstUnicastAddress;
                while let Some(u) = ip.as_ref() {
                    ip = u.Next;
                    let Some(s) = (u.Address.lpSockaddr as *const SOCKADDR_IN).as_ref() else { continue };
                    if a.OperStatus == IfOperStatusUp && s.sin_family == AF_INET {
                        let ip = Ipv4Addr::from(u32::from_be(s.sin_addr.S_un.S_addr));
                        all.push(Own { name: a.Description.to_string().unwrap_or_default(), ip });
                    }
                }
            }
        }
        return all;
    }
    Vec::new()
}
