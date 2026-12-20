//! Bluetooth LE beacon: the same out-of-band IP/port exchange as the Mac and Android apps, plus
//! signal strength for peers' distance labels.
//!
//! Payload (14 bytes): [version=1][IPv4 ×4][port BE ×2][PeerID prefix ×4][L2CAP PSM BE ×2][flags].
//! Phones and Macs leave the flags off. Flag 1: a PC that takes Bluetooth links (`ble_links.rs`).
//! Android advertises it as Service Data on the 16-bit UUID 0x4460; the Mac as the Local Name
//! "T" + base64url(payload). This app reads both.
//!
//! Windows has no public API for BLE L2CAP channels, so the PSM is always 0. Windows also refuses
//! service UUIDs and service data in a plain advertisement; a GATT service provider for 0x4460
//! may advertise both (Windows 10 2004 and later, on adapters that support the peripheral
//! role). Where it can't, the beacon only listens.

use serde::Serialize;

pub const VERSION: u8 = 1;
/// The flag of a PC that takes Bluetooth links.
const LINKS: u8 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advert {
    pub ip: Option<String>,
    pub port: u16,
    pub prefix: [u8; 4],
    pub psm: u16,
    pub links: bool,
}

/// What the setup check and settings show about Bluetooth.
#[derive(Serialize, Clone, Default, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BluetoothState {
    /// This PC has a Bluetooth LE adapter.
    pub available: bool,
    /// Its radio is on.
    pub on: bool,
    /// Listening for nearby TerraLink devices.
    pub scanning: bool,
    /// Our own beacon is on air.
    pub advertising: bool,
    /// The adapter can't advertise (no peripheral role): this PC only listens.
    pub listen_only: bool,
    /// Phones and Macs can connect to this PC and exchange messages without a network.
    pub links: bool,
}

/// The first 4 bytes of a hex PeerID.
pub fn id_prefix(peer_id: &str) -> [u8; 4] {
    let mut out = [0u8; 4];
    for (i, b) in out.iter_mut().enumerate() {
        *b = peer_id.get(i * 2..i * 2 + 2).and_then(|h| u8::from_str_radix(h, 16).ok()).unwrap_or(0);
    }
    out
}

pub fn hex(prefix: &[u8; 4]) -> String {
    prefix.iter().map(|b| format!("{b:02x}")).collect()
}

/// `links`: this PC takes Bluetooth links. None when there is nothing to advertise: no IPv4 address
/// and no links.
pub fn encode(ip: Option<&str>, port: u16, peer_id: &str, links: bool) -> Option<Vec<u8>> {
    let parts: Vec<u8> = ip.unwrap_or_default().split('.').filter_map(|p| p.parse().ok()).collect();
    let has_ip = parts.len() == 4 && port > 0;
    if !has_ip && !links {
        return None;
    }
    let mut d = vec![VERSION];
    d.extend_from_slice(if has_ip { &parts } else { &[0; 4] });
    d.extend_from_slice(&if has_ip { port } else { 0 }.to_be_bytes());
    d.extend_from_slice(&id_prefix(peer_id));
    d.extend_from_slice(&0u16.to_be_bytes());
    if links {
        d.push(LINKS);
    }
    Some(d)
}

pub fn decode(b: &[u8]) -> Option<Advert> {
    if b.len() < 11 || b[0] != VERSION {
        return None;
    }
    let port = u16::from_be_bytes([b[5], b[6]]);
    let has_ip = port > 0 && b[1] != 0;
    let psm = if b.len() >= 13 { u16::from_be_bytes([b[11], b[12]]) } else { 0 };
    let links = b.get(13).is_some_and(|f| f & LINKS != 0);
    if !has_ip && psm == 0 && !links {
        return None;
    }
    Some(Advert {
        ip: has_ip.then(|| format!("{}.{}.{}.{}", b[1], b[2], b[3], b[4])),
        port: if has_ip { port } else { 0 },
        prefix: [b[7], b[8], b[9], b[10]],
        psm,
        links,
    })
}

/// The Mac's Local Name form: "T" + unpadded base64url.
pub fn payload_from_local_name(name: &str) -> Option<Vec<u8>> {
    let s = name.strip_prefix('T')?;
    if s.len() < 8 {
        return None;
    }
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes().filter(|&c| c != b'=') {
        acc = (acc << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

pub use imp::{start, state, stop, update};
#[cfg(windows)]
pub use imp::{beacon, quiet, quiets, share, Quiet};

#[cfg(not(windows))]
mod imp {
    use super::BluetoothState;
    use tauri::AppHandle;

    pub fn start(_app: &AppHandle) {}
    pub fn update(_address: Option<String>) {}
    pub fn stop() {}
    pub fn state() -> BluetoothState {
        BluetoothState::default()
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use tauri::{AppHandle, Emitter};
    use windows::core::GUID;
    use windows::Devices::Bluetooth::Advertisement::{
        BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
        BluetoothLEAdvertisementWatcherStoppedEventArgs, BluetoothLEScanningMode,
    };
    use windows::Devices::Bluetooth::GenericAttributeProfile::{
        GattLocalCharacteristic, GattServiceProvider, GattServiceProviderAdvertisementStatus,
        GattServiceProviderAdvertisementStatusChangedEventArgs, GattServiceProviderAdvertisingParameters,
    };
    use windows::Devices::Bluetooth::{BluetoothAdapter, BluetoothError};
    use windows::Devices::Radios::{Radio, RadioState};
    use windows::Foundation::TypedEventHandler;
    use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};

    /// 0x4460 on the Bluetooth base UUID.
    const SERVICE: GUID = GUID::from_u128(0x0000_4460_0000_1000_8000_0080_5f9b_34fb);
    /// Service data, AD type 0x16, starts with the 16-bit UUID, little-endian.
    const SERVICE_DATA_16: u8 = 0x16;
    const RSSI_INTERVAL: Duration = Duration::from_secs(1);
    const ADDRESS_INTERVAL: Duration = Duration::from_secs(30);

    struct Beacon {
        app: AppHandle,
        radio: Option<Radio>,
        watcher: Option<BluetoothLEAdvertisementWatcher>,
        /// The beacon's service.
        provider: Option<GattServiceProvider>,
        /// The links' own service. It runs for as long as Bluetooth is on.
        link_service: Option<Service>,
        /// What links go through on the beacon's service, for PCs where their own doesn't work.
        characteristics: Vec<GattLocalCharacteristic>,
        /// The payload on air (None = not advertising).
        advertised: Option<Vec<u8>>,
        /// This PC's (address, port, PeerID), kept while the radio is off. None: the node is stopped.
        wanted: Option<(Option<String>, u16, String)>,
        own_prefix: [u8; 4],
        last_rssi: HashMap<[u8; 4], Instant>,
        last_address: HashMap<String, Instant>,
        state: BluetoothState,
        /// How many `Quiet` stop the advertising, and how many the listening.
        quiet: [u32; 2],
    }

    /// While it exists, Quick Share has the radio: no beacon, and no listening if it says so. The
    /// state on screen doesn't change.
    pub struct Quiet {
        listening: bool,
    }

    pub fn quiet(listening: bool) -> Quiet {
        count(listening, |n| n + 1);
        Quiet { listening }
    }

    impl Drop for Quiet {
        fn drop(&mut self) {
            count(self.listening, |n| n.saturating_sub(1));
        }
    }

    /// How many `Quiet` there are.
    pub fn quiets() -> u32 {
        BEACON.lock().unwrap().as_ref().map_or(0, |b| b.quiet[0])
    }

    /// Quick Share announces this PC too, so Windows may refuse the beacon. That says nothing about
    /// the adapter then.
    pub fn share(on: bool) {
        SHARED.store(on, Ordering::SeqCst);
    }

    /// Whether the beacon is really on air. None if it isn't meant to be.
    pub fn beacon() -> Option<bool> {
        let g = BEACON.lock().unwrap();
        let b = g.as_ref()?;
        if !b.state.on || b.state.listen_only || b.quiet[0] > 0 || b.wanted.is_none() {
            return None;
        }
        let status = b.provider.as_ref()?.AdvertisementStatus();
        Some(b.advertised.is_some() && status == Ok(GattServiceProviderAdvertisementStatus::Started))
    }

    fn count(listening: bool, change: fn(u32) -> u32) {
        let mut g = BEACON.lock().unwrap();
        let Some(b) = g.as_mut() else { return };
        b.quiet[0] = change(b.quiet[0]);
        if listening {
            b.quiet[1] = change(b.quiet[1]);
        }
        if b.quiet[0] > 0 {
            // This also ends links on the beacon's service, but not those on their own.
            if b.advertised.is_some() {
                crate::ble_links::log("beacon paused for Quick Share".into());
            }
            if let Some(p) = &b.provider {
                let _ = p.StopAdvertising();
            }
            b.advertised = None;
        } else if b.state.on {
            advertise(b);
        }
        if b.quiet[1] > 0 {
            if let Some(w) = b.watcher.take() {
                let _ = w.Stop();
            }
        } else if b.state.on {
            listen(b);
        }
    }

    static BEACON: Mutex<Option<Beacon>> = Mutex::new(None);
    static STARTED: OnceLock<()> = OnceLock::new();
    static SHARED: AtomicBool = AtomicBool::new(false);
    /// The address `update` was last given.
    static ADDRESS: Mutex<Option<String>> = Mutex::new(None);

    fn emit_state(b: &Beacon) {
        let _ = b.app.emit("bluetooth", b.state.clone());
        // Without a network, the status says whether Bluetooth still carries messages.
        crate::system::wake();
    }

    pub fn state() -> BluetoothState {
        BEACON.lock().unwrap().as_ref().map(|b| b.state.clone()).unwrap_or_default()
    }

    /// Finds the adapter and starts listening. Runs once; later calls only refresh the advert.
    pub fn start(app: &AppHandle) {
        if STARTED.set(()).is_err() {
            return;
        }
        crate::ble_links::start();
        let app = app.clone();
        std::thread::Builder::new()
            .name("terralink-ble".into())
            .spawn(move || {
                let adapter = BluetoothAdapter::GetDefaultAsync().and_then(|op| op.get()).ok();
                let mut b = Beacon {
                    app,
                    radio: None,
                    watcher: None,
                    provider: None,
                    link_service: None,
                    characteristics: Vec::new(),
                    advertised: None,
                    wanted: None,
                    own_prefix: [0; 4],
                    last_rssi: HashMap::new(),
                    last_address: HashMap::new(),
                    state: BluetoothState::default(),
                    quiet: [0; 2],
                };
                if let Some(a) = adapter.filter(|a| a.IsLowEnergySupported().unwrap_or(false)) {
                    b.state.available = true;
                    b.state.listen_only = !a.IsPeripheralRoleSupported().unwrap_or(false);
                    b.radio = a.GetRadioAsync().and_then(|op| op.get()).ok();
                    if let Some(r) = &b.radio {
                        b.state.on = r.State().map(|s| s == RadioState::On).unwrap_or(false);
                        let _ = r.StateChanged(&TypedEventHandler::<Radio, windows::core::IInspectable>::new(|r, _| {
                            let on = r.as_ref().and_then(|r| r.State().ok()) == Some(RadioState::On);
                            std::thread::spawn(move || power_changed(on));
                            Ok(())
                        }));
                    }
                }
                let on = b.state.on;
                *BEACON.lock().unwrap() = Some(b);
                power_changed(on);
                // The address may have come before this thread was ready for it.
                let address = ADDRESS.lock().unwrap().clone();
                update(address);
            })
            .expect("ble thread");
    }

    /// Advertises this PC and its address, if it has one. Stops when the node has. Cheap when
    /// nothing changed.
    pub fn update(address: Option<String>) {
        ADDRESS.lock().unwrap().clone_from(&address);
        let wanted = terralink_core::local_identity().map(|id| (address, id.listen_port, id.peer_id));
        let mut g = BEACON.lock().unwrap();
        let Some(b) = g.as_mut() else { return };
        if let Some((.., peer_id)) = &wanted {
            b.own_prefix = id_prefix(peer_id);
        }
        b.wanted = wanted;
        if b.state.on {
            advertise(b);
        }
    }

    pub fn stop() {
        crate::ble_links::finish();
        let mut g = BEACON.lock().unwrap();
        if let Some(b) = g.as_mut() {
            b.wanted = None;
            if let Some(w) = b.watcher.take() {
                let _ = w.Stop();
            }
            if let Some(p) = b.provider.take() {
                let _ = p.StopAdvertising();
            }
            if let Some((p, _)) = b.link_service.take() {
                let _ = p.StopAdvertising();
            }
            b.advertised = None;
        }
    }

    fn power_changed(on: bool) {
        let mut g = BEACON.lock().unwrap();
        let Some(b) = g.as_mut() else { return };
        b.state.on = on;
        if on {
            listen(b);
            advertise(b);
        } else {
            // The radio took the watcher, the advert and the links with it.
            b.watcher = None;
            b.provider = None;
            b.link_service = None;
            b.characteristics.clear();
            b.advertised = None;
            b.state.links = false;
            b.state.scanning = false;
            b.state.advertising = false;
        }
        emit_state(b);
        drop(g);
        if !on {
            crate::ble_links::close_all("Bluetooth was switched off");
        }
    }

    fn listen(b: &mut Beacon) {
        if b.watcher.is_some() || !b.state.available || b.quiet[1] > 0 {
            return;
        }
        let made = (|| -> windows::core::Result<BluetoothLEAdvertisementWatcher> {
            let w = BluetoothLEAdvertisementWatcher::new()?;
            // Active: the Mac's Local Name can arrive in the scan response.
            w.SetScanningMode(BluetoothLEScanningMode::Active)?;
            w.Received(&TypedEventHandler::<BluetoothLEAdvertisementWatcher, BluetoothLEAdvertisementReceivedEventArgs>::new(
                |_, args| {
                    if let Some(a) = args.as_ref() {
                        received(a);
                    }
                    Ok(())
                },
            ))?;
            w.Stopped(&TypedEventHandler::<BluetoothLEAdvertisementWatcher, BluetoothLEAdvertisementWatcherStoppedEventArgs>::new(
                |w, _| {
                    let stopped = w.cloned();
                    std::thread::spawn(move || {
                        let mut g = BEACON.lock().unwrap();
                        // Not if another has taken its place, or it was stopped for a while.
                        if let Some(b) = g.as_mut().filter(|b| b.watcher == stopped) {
                            b.watcher = None;
                            b.state.scanning = false;
                            emit_state(b);
                        }
                    });
                    Ok(())
                },
            ))?;
            w.Start()?;
            Ok(w)
        })();
        match made {
            Ok(w) => {
                b.watcher = Some(w);
                b.state.scanning = true;
            }
            Err(e) => eprintln!("ble: scan failed: {e}"),
        }
    }

    fn advertise(b: &mut Beacon) {
        if b.state.listen_only || b.quiet[0] > 0 {
            return;
        }
        if b.link_service.is_none() && b.wanted.is_some() {
            b.link_service = crate::ble_links::publish()
                .inspect_err(|e| crate::ble_links::log(format!("no service of their own for links: {e}")))
                .ok();
        }
        if b.provider.is_none() && b.wanted.is_some() {
            match service() {
                Ok(Some((provider, characteristics))) => {
                    b.provider = Some(provider);
                    b.characteristics = characteristics;
                }
                Ok(None) => b.state.listen_only = true,
                Err(e) => {
                    eprintln!("ble: no service: {e}");
                    b.state.listen_only = true;
                }
            }
            if b.state.listen_only {
                return emit_state(b);
            }
        }
        let links = b.link_service.is_some() || !b.characteristics.is_empty();
        b.state.links = links;
        let payload = b.wanted.as_ref().and_then(|(ip, port, id)| encode(ip.as_deref(), *port, id, links));
        if payload == b.advertised {
            return;
        }
        if let Some(p) = &b.provider {
            let _ = p.StopAdvertising();
        }
        b.advertised = None;
        b.state.advertising = false;
        let Some(payload) = payload else { return emit_state(b) };
        let result = (|| -> windows::core::Result<()> {
            let Some(provider) = &b.provider else { return Ok(()) };
            crate::ble_links::log(format!("beacon of {} bytes", payload.len()));
            let params = GattServiceProviderAdvertisingParameters::new()?;
            params.SetIsDiscoverable(true)?;
            params.SetIsConnectable(true)?;
            params.SetServiceData(&buffer(&payload)?)?;
            provider.StartAdvertisingWithParameters(&params)
        })();
        match result {
            Ok(()) => {
                b.advertised = Some(payload);
                b.state.advertising = true;
            }
            Err(e) if SHARED.load(Ordering::SeqCst) => {
                crate::ble_links::log(format!("no beacon beside Quick Share: {e}"));
            }
            Err(e) => {
                // Older Windows (before 10 2004) has no service data on a provider. Nobody can find
                // this PC to connect to it, then.
                b.state.links = false;
                eprintln!("ble: advertising failed: {e}");
                b.state.listen_only = true;
            }
        }
        emit_state(b);
    }

    pub type Service = (GattServiceProvider, Vec<GattLocalCharacteristic>);

    /// The beacon's service, with what links need. None if Windows refuses it.
    fn service() -> windows::core::Result<Option<Service>> {
        let r = GattServiceProvider::CreateAsync(SERVICE)?.get()?;
        if r.Error()? != BluetoothError::Success {
            return Ok(None);
        }
        let provider = r.ServiceProvider()?;
        provider.AdvertisementStatusChanged(
            &TypedEventHandler::<_, GattServiceProviderAdvertisementStatusChangedEventArgs>::new(move |_, args| {
                if let Some(a) = args.as_ref() {
                    crate::ble_links::log(format!("beacon: {:?}, {:?}", a.Status()?, a.Error()?));
                }
                Ok(())
            }),
        )?;
        // Without links the beacon still tells others this PC's address.
        let characteristics = crate::ble_links::serve(&provider).unwrap_or_else(|e| {
            eprintln!("ble: no links: {e}");
            Vec::new()
        });
        Ok(Some((provider, characteristics)))
    }

    fn buffer(bytes: &[u8]) -> windows::core::Result<IBuffer> {
        let w = DataWriter::new()?;
        w.WriteBytes(bytes)?;
        w.DetachBuffer()
    }

    fn bytes(buf: &IBuffer) -> windows::core::Result<Vec<u8>> {
        let mut v = vec![0u8; buf.Length()? as usize];
        DataReader::FromBuffer(buf)?.ReadBytes(&mut v)?;
        Ok(v)
    }

    /// The beacon payload in an advertisement: service data for 0x4460, or the Mac's Local Name.
    fn payload_of(a: &BluetoothLEAdvertisementReceivedEventArgs) -> Option<Vec<u8>> {
        let adv = a.Advertisement().ok()?;
        if let Ok(sections) = adv.DataSections() {
            for s in sections {
                if s.DataType().ok() != Some(SERVICE_DATA_16) {
                    continue;
                }
                let d = s.Data().ok().and_then(|b| bytes(&b).ok())?;
                if d.len() > 2 && d[0] == 0x60 && d[1] == 0x44 {
                    return Some(d[2..].to_vec());
                }
            }
        }
        payload_from_local_name(&adv.LocalName().ok()?.to_string())
    }

    fn received(a: &BluetoothLEAdvertisementReceivedEventArgs) {
        let Some(advert) = payload_of(a).and_then(|p| decode(&p)) else { return };
        let rssi = a.RawSignalStrengthInDBm().unwrap_or(-127);
        let now = Instant::now();
        let (report_rssi, report_address) = {
            let mut g = BEACON.lock().unwrap();
            let Some(b) = g.as_mut() else { return };
            if advert.prefix == b.own_prefix {
                return;
            }
            let report_rssi = rssi > -127
                && rssi < 20
                && b.last_rssi.get(&advert.prefix).is_none_or(|t| now.duration_since(*t) >= RSSI_INTERVAL);
            if report_rssi {
                b.last_rssi.insert(advert.prefix, now);
            }
            let report_address = advert.ip.as_ref().map(|ip| format!("{ip}:{}", advert.port)).filter(|key| {
                let due = b.last_address.get(key).is_none_or(|t| now.duration_since(*t) >= ADDRESS_INTERVAL);
                if due {
                    b.last_address.insert(key.clone(), now);
                }
                due
            });
            (report_rssi, report_address)
        };
        if report_rssi {
            terralink_core::update_peer_rssi(hex(&advert.prefix), rssi);
        }
        if report_address.is_some() {
            if let Some(ip) = advert.ip {
                let _ = terralink_core::register_external_peer(ip, advert.port);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let p = encode(Some("192.168.1.14"), 45001, "a3f9c2e17b4d", false).unwrap();
        assert_eq!(p.len(), 13);
        let a = decode(&p).unwrap();
        assert_eq!(a.ip.as_deref(), Some("192.168.1.14"));
        assert_eq!(a.port, 45001);
        assert_eq!(a.prefix, [0xa3, 0xf9, 0xc2, 0xe1]);
        assert_eq!(a.psm, 0);
        assert_eq!(hex(&a.prefix), "a3f9c2e1");
    }

    #[test]
    fn nothing_without_an_address() {
        assert_eq!(encode(None, 45001, "a3f9c2e1", false), None);
        assert_eq!(encode(Some("fe80::1"), 45001, "a3f9c2e1", false), None);
    }

    #[test]
    fn a_pc_that_takes_links() {
        // As the phone and Mac tests read it.
        let p = encode(None, 45001, "a3f9c2e1", true).unwrap();
        assert_eq!(p, [1, 0, 0, 0, 0, 0, 0, 0xa3, 0xf9, 0xc2, 0xe1, 0, 0, 1]);
        let a = decode(&p).unwrap();
        assert!(a.links && a.ip.is_none() && a.psm == 0);
        // Before 1.3.0 nobody reads the last byte: without an address, there is nothing for them.
        assert_eq!(decode(&p[..13]), None);
        let both = decode(&encode(Some("10.0.0.7"), 45001, "a3f9c2e1", true).unwrap()).unwrap();
        assert!(both.links && both.ip.as_deref() == Some("10.0.0.7"));
    }

    #[test]
    fn reads_the_mac_local_name() {
        // A Bluetooth-only Mac: no IP, PSM 0x0081.
        let payload = [1u8, 0, 0, 0, 0, 0, 0, 0xde, 0xad, 0xbe, 0xef, 0x00, 0x81];
        // base64url of the payload, without padding (as the Mac sends it).
        let name = "TAQAAAAAAAN6tvu8AgQ";
        assert_eq!(payload_from_local_name(name).unwrap(), payload);
        let a = decode(&payload).unwrap();
        assert_eq!(a.ip, None);
        assert_eq!(a.psm, 0x81);
        // An ordinary device name is not a beacon.
        assert_eq!(payload_from_local_name("TerraLink").and_then(|p| decode(&p)), None);
    }

    #[test]
    fn reads_old_eleven_byte_beacons() {
        let p = [1u8, 10, 0, 0, 7, 0xaf, 0xc9, 1, 2, 3, 4];
        let a = decode(&p).unwrap();
        assert_eq!(a.ip.as_deref(), Some("10.0.0.7"));
        assert_eq!(a.port, 45001);
    }
}
