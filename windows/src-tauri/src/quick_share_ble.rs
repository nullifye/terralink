//! Quick Share over Bluetooth, for devices that share no Wi-Fi. Windows gives apps no L2CAP
//! channels, so this uses GATT. Separate from `ble.rs`, which is TerraLink's beacon. What the
//! bytes mean is in the `quickshare` crate; the method is that of google/nearby's Windows code.

use quickshare::{advert_version, BleAdvert, Gatt, Link, BLE_SERVICE, GATT_ADVERT, GATT_INDICATE, GATT_SMALL, GATT_WRITE};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{Result, GUID};
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher, BluetoothLEScanningMode,
};
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattCharacteristicProperties, GattClientCharacteristicConfigurationDescriptorValue,
    GattCommunicationStatus, GattDeviceService, GattLocalCharacteristic, GattLocalCharacteristicParameters,
    GattProtectionLevel, GattServiceProvider, GattServiceProviderAdvertisementStatus,
    GattServiceProviderAdvertisementStatusChangedEventArgs, GattServiceProviderAdvertisingParameters, GattSession,
    GattSessionStatus, GattSessionStatusChangedEventArgs, GattSubscribedClient, GattValueChangedEventArgs,
    GattWriteOption, GattWriteRequestedEventArgs,
};
use windows::Devices::Bluetooth::{
    BluetoothAddressType, BluetoothCacheMode, BluetoothError, BluetoothLEDevice, BluetoothLEPreferredConnectionParameters,
};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};

/// Service data, AD type 0x16, starts with the 16-bit UUID, little-endian.
const SERVICE_DATA_16: u8 = 0x16;
const SERVICE_16: [u8; 2] = [0xF3, 0xFE];
/// What the packet header and GATT's own take from the MTU.
const ATT: usize = 3;
const SHORTEST_HEADER: usize = 15;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn guid(s: &str) -> GUID {
    GUID::from_u128(u128::from_str_radix(&s.replace('-', ""), 16).unwrap_or_default())
}

fn buffer(bytes: &[u8]) -> Result<IBuffer> {
    let w = DataWriter::new()?;
    w.WriteBytes(bytes)?;
    w.DetachBuffer()
}

fn bytes(buf: &IBuffer) -> Result<Vec<u8>> {
    let mut v = vec![0u8; buf.Length()? as usize];
    DataReader::FromBuffer(buf)?.ReadBytes(&mut v)?;
    Ok(v)
}

/// Where a device was heard. Phones change it every few minutes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Address {
    pub at: u64,
    pub random: bool,
    /// Which of the device's Quick Share services was heard, as `advert_version` gives it. A phone
    /// has one for each app that offers Quick Share. 0 if unknown.
    pub version: u32,
}

// ---- looking for devices ----

pub struct Scanner(BluetoothLEAdvertisementWatcher);

impl Scanner {
    /// `heard` gets the Quick Share service data of each announcement, and its strength in dBm.
    pub fn start(heard: impl Fn(Address, Vec<u8>, i16) + Send + 'static) -> Result<Self> {
        let w = BluetoothLEAdvertisementWatcher::new()?;
        w.SetScanningMode(BluetoothLEScanningMode::Active)?;
        w.Received(&TypedEventHandler::<_, BluetoothLEAdvertisementReceivedEventArgs>::new(move |_, args| {
            let Some(a) = args.as_ref() else { return Ok(()) };
            for s in a.Advertisement()?.DataSections()? {
                if s.DataType()? != SERVICE_DATA_16 {
                    continue;
                }
                if let Some(data) = bytes(&s.Data()?)?.strip_prefix(&SERVICE_16) {
                    let random = a.BluetoothAddressType()? != BluetoothAddressType::Public;
                    heard(Address { at: a.BluetoothAddress()?, random, version: 0 }, data.to_vec(), a.RawSignalStrengthInDBm()?);
                }
            }
            Ok(())
        }))?;
        w.Start()?;
        Ok(Self(w))
    }
}

impl Drop for Scanner {
    fn drop(&mut self) {
        let _ = self.0.Stop();
    }
}

// ---- connecting to a device ----

/// Standard Bluetooth: what a device calls itself.
const GENERIC_ACCESS: &str = "00001800-0000-1000-8000-00805f9b34fb";
const DEVICE_NAME: &str = "00002a00-0000-1000-8000-00805f9b34fb";

struct Remote {
    device: BluetoothLEDevice,
    service: GattDeviceService,
    all: Vec<GattCharacteristic>,
    others: Vec<GattDeviceService>,
}

impl Remote {
    fn open(a: Address, log: fn(String)) -> std::result::Result<Self, String> {
        let kind = if a.random { BluetoothAddressType::Random } else { BluetoothAddressType::Public };
        let device = BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(a.at, kind)
            .and_then(|d| d.get())
            .map_err(|e| format!("Windows doesn't know the address: {e}"))?;
        Self::look(&device, a.version, log).unwrap_or_else(|e| Err(format!("connecting failed: {e}"))).inspect_err(|_| {
            let _ = device.Close();
        })
    }

    /// Asks for all services. Asking for ours alone finds nothing on Android, which offers it in a
    /// separate, simpler way.
    fn look(device: &BluetoothLEDevice, version: u32, log: fn(String)) -> Result<std::result::Result<Self, String>> {
        for mode in [BluetoothCacheMode::Uncached, BluetoothCacheMode::Uncached, BluetoothCacheMode::Cached] {
            let found = device.GetGattServicesWithCacheModeAsync(mode)?.get()?;
            let status = found.Status()?;
            let all: Vec<GattDeviceService> = found.Services()?.into_iter().collect();
            let ids: Vec<_> = all.iter().filter_map(|s| s.Uuid().ok()).collect();
            log(format!("services ({mode:?}, {status:?}): {ids:?}"));
            let (quick, others): (Vec<_>, Vec<_>) =
                all.into_iter().partition(|s| s.Uuid().is_ok_and(|u| u == guid(BLE_SERVICE)));
            if quick.is_empty() {
                thread::sleep(Duration::from_millis(500));
                continue;
            }
            let mut quick = quick
                .into_iter()
                .map(|service| {
                    let found = service.GetCharacteristicsWithCacheModeAsync(BluetoothCacheMode::Uncached)?.get()?;
                    let all: Vec<GattCharacteristic> = found.Characteristics()?.into_iter().collect();
                    let one = |c: &GattCharacteristic| Some(format!("{:?} {:?}", c.Uuid().ok()?, c.CharacteristicProperties().ok()?));
                    let names: Vec<_> = all.iter().filter_map(one).collect();
                    log(format!("characteristics ({:?}): {names:?}", found.Status()?));
                    Ok((service, all))
                })
                .collect::<Result<Vec<_>>>()?;
            let chosen = Self::choose(&quick, version);
            if quick.len() > 1 {
                log(format!("{} Quick Share services; the one heard is number {}", quick.len(), chosen + 1));
            }
            let (service, all) = quick.swap_remove(chosen);
            for (s, _) in quick {
                let _ = s.Close();
            }
            return Ok(Ok(Self { device: device.clone(), service, all, others }));
        }
        Ok(Err("it has no Quick Share service".into()))
    }

    /// One app's service holds its full announcement, which matches what was heard. Android's own
    /// Quick Share has none.
    fn choose(quick: &[(GattDeviceService, Vec<GattCharacteristic>)], version: u32) -> usize {
        if quick.len() < 2 {
            return 0;
        }
        let advert = |all: &[GattCharacteristic]| -> Option<Vec<u8>> {
            let c = all.iter().find(|c| c.Uuid().is_ok_and(|u| u == guid(GATT_ADVERT)))?;
            let v = c.ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached).ok()?.get().ok()?;
            (v.Status().ok()? == GattCommunicationStatus::Success).then(|| bytes(&v.Value().ok()?).ok())?
        };
        let adverts: Vec<_> = quick.iter().map(|(_, all)| advert(all)).collect();
        adverts
            .iter()
            .position(|a| a.as_deref().is_some_and(|a| version != 0 && advert_version(a) == version))
            .or_else(|| adverts.iter().position(Option::is_none))
            .unwrap_or(0)
    }

    fn find(&self, id: &str) -> Option<&GattCharacteristic> {
        self.all.iter().find(|c| c.Uuid().is_ok_and(|u| u == guid(id)))
    }

    /// The Bluetooth name of the device.
    fn name(&self) -> Result<String> {
        for s in &self.others {
            if s.Uuid()? == guid(GENERIC_ACCESS) {
                for c in s.GetCharacteristicsForUuidAsync(guid(DEVICE_NAME))?.get()?.Characteristics()? {
                    let v = c.ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)?.get()?;
                    if v.Status()? == GattCommunicationStatus::Success {
                        return Ok(String::from_utf8_lossy(&bytes(&v.Value()?)?).into_owned());
                    }
                }
            }
        }
        Ok(self.device.Name()?.to_string())
    }

    fn close(&self) {
        for s in &self.others {
            let _ = s.Close();
        }
        let _ = self.service.Close();
        let _ = self.device.Close();
    }
}

/// Who a device is that only sends a short announcement.
pub struct Asked {
    /// Its full announcement, if it lets others read that.
    pub advert: Option<Vec<u8>>,
    pub bluetooth_name: Option<String>,
}

/// The error is for a log.
pub fn ask(a: Address, log: fn(String)) -> std::result::Result<Asked, String> {
    let r = Remote::open(a, log)?;
    let read = || -> Result<Option<Vec<u8>>> {
        let Some(c) = r.find(GATT_ADVERT) else { return Ok(None) };
        let v = c.ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)?.get()?;
        Ok(if v.Status()? == GattCommunicationStatus::Success { Some(bytes(&v.Value()?)?) } else { None })
    };
    let advert = read().unwrap_or_else(|e| {
        log(format!("reading the announcement failed: {e}"));
        None
    });
    let name = r.name();
    log(format!("Bluetooth name: {name:?}"));
    r.close();
    Ok(Asked { advert, bluetooth_name: name.ok().filter(|n| !n.trim().is_empty()) })
}

/// Connects for a transfer. The error is for a log.
pub fn connect(a: Address, log: fn(String)) -> std::result::Result<Link, String> {
    let r = Remote::open(a, log)?;
    let gatt = gatt_to(&r, log).unwrap_or_else(|e| Err(format!("subscribing failed: {e}")));
    let gatt = gatt.inspect_err(|_| r.close())?;
    Link::gatt(gatt, true).map_err(|e| format!("no answer to the connection request: {e:?}"))
}

fn gatt_to(r: &Remote, log: fn(String)) -> Result<std::result::Result<Gatt, String>> {
    let (Some(to), Some(from)) = (r.find(GATT_WRITE), r.find(GATT_INDICATE)) else {
        return Ok(Err("it takes no connections".into()));
    };
    // Several times faster, if Windows can: from version 11 on. It lasts as long as `fast`.
    let fast = BluetoothLEPreferredConnectionParameters::ThroughputOptimized()
        .and_then(|p| r.device.RequestPreferredConnectionParameters(&p));
    log(format!("faster connection: {:?}", fast.as_ref().map(|f| f.Status())));
    let session = r.service.Session()?;
    session.SetMaintainConnection(true)?;

    let (tx, packets) = channel();
    let tx = Arc::new(Mutex::new(Some(tx)));
    let got = tx.clone();
    let on_value = from.ValueChanged(&TypedEventHandler::<_, GattValueChangedEventArgs>::new(move |_, args| {
        if let (Some(a), Some(tx)) = (args.as_ref(), lock(&got).as_ref()) {
            let _ = tx.send(bytes(&a.CharacteristicValue()?)?);
        }
        Ok(())
    }))?;
    let gone = tx.clone();
    session.SessionStatusChanged(&ended(move || *lock(&gone) = None))?;

    let indicate = GattClientCharacteristicConfigurationDescriptorValue::Indicate;
    let status = from.WriteClientCharacteristicConfigurationDescriptorAsync(indicate)?.get()?;
    if status != GattCommunicationStatus::Success {
        return Ok(Err(format!("subscribing failed: {status:?}")));
    }
    let max_packet = usize::from(session.MaxPduSize()?).saturating_sub(ATT);
    log(format!("subscribed; packets of {max_packet} bytes, replies of {GATT_SMALL}"));

    let (to, from, closed) = (to.clone(), from.clone(), AtomicBool::new(false));
    let (device, service) = (r.device.clone(), r.service.clone());
    Ok(Ok(Gatt {
        send: Box::new(move |p| {
            let write = || to.WriteValueWithOptionAsync(&buffer(p)?, GattWriteOption::WriteWithResponse)?.get();
            write().is_ok_and(|s| s == GattCommunicationStatus::Success)
        }),
        packets,
        max_packet,
        max_reply: GATT_SMALL,
        close: Arc::new(move || {
            *lock(&tx) = None;
            if closed.swap(true, Ordering::SeqCst) {
                return;
            }
            let time = device.GetConnectionParameters().and_then(|p| p.ConnectionInterval());
            log(format!("the time between packets was {time:?} x 1.25 ms"));
            if let Ok(f) = &fast {
                let _ = f.Close();
            }
            let _ = from.RemoveValueChanged(on_value);
            let _ = session.SetMaintainConnection(false);
            let _ = service.Close();
            let _ = device.Close();
        }),
    }))
}

fn ended(then: impl Fn() + Send + 'static) -> TypedEventHandler<GattSession, GattSessionStatusChangedEventArgs> {
    TypedEventHandler::new(move |_, args: windows::core::Ref<GattSessionStatusChangedEventArgs>| {
        if args.as_ref().is_some_and(|a| a.Status() == Ok(GattSessionStatus::Closed)) {
            then();
        }
        Ok(())
    })
}

// ---- being found ----

type Open = Arc<Mutex<HashMap<String, Sender<Vec<u8>>>>>;

/// Announces this PC and takes connections, until dropped.
pub struct Host {
    provider: GattServiceProvider,
    params: GattServiceProviderAdvertisingParameters,
    /// Windows still says "started" after it was told to stop.
    hidden: AtomicBool,
    open: Open,
    _characteristics: Vec<GattLocalCharacteristic>,
}

impl Host {
    /// `advert` is from `Hub::bluetooth_advert(0)`. `connected` runs on a thread of its own. Takes
    /// some seconds if Windows refuses.
    pub fn start(
        advert: &BleAdvert,
        connected: Arc<dyn Fn(Link) + Send + Sync>,
        log: fn(String),
    ) -> std::result::Result<Self, String> {
        // An announcement holds 31 bytes, and Windows needs some itself. It took only the short form
        // where this was tried. The long one is for devices that don't read that. The last two bytes
        // are the number of the channel, which may be left out.
        let short = &advert.short_header[..];
        let shortest = short.get(..SHORTEST_HEADER).unwrap_or(short);
        let long = &advert.header[..];
        for (discoverable, data) in [(true, short), (false, long), (true, shortest)] {
            match Self::make(advert, data, connected.clone(), discoverable, log) {
                Ok(Ok(host)) => return Ok(host),
                Ok(Err(e)) => log(e),
                Err(e) => log(format!("announcing failed: {e}")),
            }
            // For Windows to let go of the last one.
            thread::sleep(Duration::from_millis(500));
        }
        Err("Windows doesn't announce this PC".into())
    }

    fn make(
        advert: &BleAdvert,
        data: &[u8],
        connected: Arc<dyn Fn(Link) + Send + Sync>,
        discoverable: bool,
        log: fn(String),
    ) -> Result<std::result::Result<Self, String>> {
        let made = GattServiceProvider::CreateAsync(guid(BLE_SERVICE))?.get()?;
        if made.Error()? != BluetoothError::Success {
            return Ok(Err(format!("no Bluetooth service: {:?}", made.Error()?)));
        }
        let provider = made.ServiceProvider()?;
        let service = provider.Service()?;
        let add = |id: &str, p: GattCharacteristicProperties, value: Option<&[u8]>| -> Result<GattLocalCharacteristic> {
            let params = GattLocalCharacteristicParameters::new()?;
            params.SetCharacteristicProperties(p)?;
            params.SetReadProtectionLevel(GattProtectionLevel::Plain)?;
            params.SetWriteProtectionLevel(GattProtectionLevel::Plain)?;
            if let Some(v) = value {
                params.SetStaticValue(&buffer(v)?)?;
            }
            service.CreateCharacteristicAsync(guid(id), &params)?.get()?.Characteristic()
        };
        let full = add(GATT_ADVERT, GattCharacteristicProperties::Read, Some(&advert.full))?;
        let from = add(GATT_WRITE, GattCharacteristicProperties::Write, None)?;
        let to = add(GATT_INDICATE, GattCharacteristicProperties::Indicate, None)?;

        let open = Open::default();
        let (inner, answers) = (open.clone(), to.clone());
        from.WriteRequested(&TypedEventHandler::<_, GattWriteRequestedEventArgs>::new(move |_, args| {
            let Some(args) = args.as_ref() else { return Ok(()) };
            let deferral = args.GetDeferral()?;
            let take = || -> Result<()> {
                let request = args.GetRequestAsync()?.get()?;
                let packet = bytes(&request.Value()?)?;
                let session = args.Session()?;
                let id = session.DeviceId()?.Id()?.to_string();
                if packet.first().is_some_and(|h| h & 0x8F == 0x80) {
                    // The first packet of a connection.
                    let (tx, packets) = channel();
                    lock(&inner).insert(id.clone(), tx);
                    let (open, answers, connected, id) = (inner.clone(), answers.clone(), connected.clone(), id.clone());
                    thread::spawn(move || match gatt_from(&session, answers, open, id, packets) {
                        Ok(Some(g)) => match Link::gatt(g, false) {
                            Ok(link) => connected(link),
                            Err(e) => log(format!("a device stopped connecting: {e:?}")),
                        },
                        Ok(None) => log("a device connected but doesn't listen".into()),
                        Err(e) => log(format!("a device failed to connect: {e}")),
                    });
                }
                if let Some(tx) = lock(&inner).get(&id) {
                    let _ = tx.send(packet);
                }
                // After taking it, so that packets stay in order.
                if request.Option()? == GattWriteOption::WriteWithResponse {
                    request.Respond()?;
                }
                Ok(())
            };
            let result = take();
            deferral.Complete()?;
            result
        }))?;

        provider.AdvertisementStatusChanged(
            &TypedEventHandler::<_, GattServiceProviderAdvertisementStatusChangedEventArgs>::new(move |_, args| {
                if let Some(a) = args.as_ref() {
                    log(format!("announcement: {:?}, {:?}", a.Status()?, a.Error()?));
                }
                Ok(())
            }),
        )?;
        let params = GattServiceProviderAdvertisingParameters::new()?;
        params.SetIsDiscoverable(discoverable)?;
        params.SetIsConnectable(true)?;
        params.SetServiceData(&buffer(data)?)?;
        log(format!("announcing {} bytes, discoverable {discoverable}", data.len()));
        provider.StartAdvertisingWithParameters(&params)?;
        // Windows may say "aborted" at once and still start a moment later, so only time tells.
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            match provider.AdvertisementStatus()? {
                // Without all the data there is nothing for phones to recognise.
                GattServiceProviderAdvertisementStatus::Started => break,
                s if Instant::now() > until => {
                    let _ = provider.StopAdvertising();
                    return Ok(Err(format!("no announcement: {s:?}")));
                }
                _ => thread::sleep(Duration::from_millis(50)),
            }
        }
        Ok(Ok(Self { provider, params, hidden: AtomicBool::new(false), open, _characteristics: vec![full, from, to] }))
    }
}

impl Host {
    /// On air again after `hide`, or after Windows stopped it.
    pub fn show(&self) -> Result<()> {
        if self.on_air() {
            return Ok(());
        }
        self.hidden.store(false, Ordering::SeqCst);
        self.provider.StartAdvertisingWithParameters(&self.params)
    }

    pub fn on_air(&self) -> bool {
        !self.hidden.load(Ordering::SeqCst)
            && self.provider.AdvertisementStatus() == Ok(GattServiceProviderAdvertisementStatus::Started)
    }

    /// A device is connected and says something.
    pub fn busy(&self) -> bool {
        !lock(&self.open).is_empty()
    }

    /// Nobody new can connect, but open connections go on.
    pub fn hide(&self) {
        self.hidden.store(true, Ordering::SeqCst);
        let _ = self.provider.StopAdvertising();
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.hide();
        lock(&self.open).clear();
    }
}

/// The way back to a device that connected to us. None if it doesn't listen.
fn gatt_from(
    session: &GattSession,
    answers: GattLocalCharacteristic,
    open: Open,
    id: String,
    packets: std::sync::mpsc::Receiver<Vec<u8>>,
) -> Result<Option<Gatt>> {
    let until = Instant::now() + Duration::from_secs(3);
    let client: GattSubscribedClient = loop {
        let mine = |c: &GattSubscribedClient| {
            c.Session().and_then(|s| s.DeviceId()).and_then(|d| d.Id()).is_ok_and(|i| i == id.as_str())
        };
        if let Some(c) = answers.SubscribedClients()?.into_iter().find(mine) {
            break c;
        }
        if Instant::now() > until {
            lock(&open).remove(&id);
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(20));
    };
    let (gone, key) = (open.clone(), id.clone());
    session.SessionStatusChanged(&ended(move || {
        lock(&gone).remove(&key);
    }))?;
    let session = session.clone();
    let max_packet = usize::from(session.MaxPduSize()?).saturating_sub(ATT);
    Ok(Some(Gatt {
        max_packet,
        max_reply: max_packet,
        send: Box::new(move |p| {
            // Keeps the session, and with it the word of its end.
            let _ = &session;
            let tell = || answers.NotifyValueForSubscribedClientAsync(&buffer(p)?, &client)?.get()?.Status();
            tell().is_ok_and(|s| s == GattCommunicationStatus::Success)
        }),
        packets,
        close: Arc::new(move || {
            lock(&open).remove(&id);
        }),
    }))
}
