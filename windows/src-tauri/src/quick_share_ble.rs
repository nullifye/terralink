//! Quick Share over Bluetooth, for devices that share no Wi-Fi. Windows gives apps no L2CAP
//! channels, so this uses GATT. Separate from `ble.rs`, which is TerraLink's beacon. What the
//! bytes mean is in the `quickshare` crate; the method is that of google/nearby's Windows code.

use quickshare::{BleAdvert, Gatt, Link, BLE_SERVICE, GATT_ADVERT, GATT_INDICATE, GATT_WRITE};
use std::collections::HashMap;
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
    GattProtectionLevel, GattServiceProvider, GattServiceProviderAdvertisingParameters, GattSession,
    GattSessionStatus, GattSessionStatusChangedEventArgs, GattSubscribedClient, GattValueChangedEventArgs,
    GattWriteOption, GattWriteRequestedEventArgs,
};
use windows::Devices::Bluetooth::{BluetoothAddressType, BluetoothCacheMode, BluetoothError, BluetoothLEDevice};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};

/// Service data, AD type 0x16, starts with the 16-bit UUID, little-endian.
const SERVICE_DATA_16: u8 = 0x16;
const SERVICE_16: [u8; 2] = [0xF3, 0xFE];
/// What the packet header and GATT's own take from the MTU.
const ATT: usize = 3;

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
                    heard(Address { at: a.BluetoothAddress()?, random }, data.to_vec(), a.RawSignalStrengthInDBm()?);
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

struct Remote {
    device: BluetoothLEDevice,
    service: GattDeviceService,
    all: Vec<GattCharacteristic>,
}

impl Remote {
    fn open(a: Address) -> std::result::Result<Self, String> {
        let say = |what: &str| format!("{what} failed");
        let kind = if a.random { BluetoothAddressType::Random } else { BluetoothAddressType::Public };
        let open = || -> Result<std::result::Result<Self, String>> {
            let device = BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(a.at, kind)?.get()?;
            let found = device.GetGattServicesForUuidWithCacheModeAsync(guid(BLE_SERVICE), BluetoothCacheMode::Uncached)?.get()?;
            if found.Status()? != GattCommunicationStatus::Success {
                let _ = device.Close();
                return Ok(Err(format!("{}: {:?}", say("connecting"), found.Status()?)));
            }
            let Some(service) = found.Services()?.into_iter().next() else {
                let _ = device.Close();
                return Ok(Err("it has no Quick Share service".into()));
            };
            let found = service.GetCharacteristicsWithCacheModeAsync(BluetoothCacheMode::Uncached)?.get()?;
            let all = found.Characteristics()?.into_iter().collect();
            Ok(Ok(Self { device, service, all }))
        };
        open().unwrap_or_else(|e| Err(format!("{}: {e}", say("connecting"))))
    }

    fn find(&self, id: &str) -> Option<&GattCharacteristic> {
        self.all.iter().find(|c| c.Uuid().is_ok_and(|u| u == guid(id)))
    }

    fn describe(&self) -> Vec<String> {
        let one = |c: &GattCharacteristic| Some(format!("{:?} {:?}", c.Uuid().ok()?, c.CharacteristicProperties().ok()?));
        self.all.iter().filter_map(one).collect()
    }

    fn close(&self) {
        let _ = self.service.Close();
        let _ = self.device.Close();
    }
}

/// The full announcement of a device that only sends a short one. The error is for a log.
pub fn read_advert(a: Address) -> std::result::Result<Vec<u8>, String> {
    let r = Remote::open(a)?;
    let read = || -> Result<Option<Vec<u8>>> {
        let Some(c) = r.find(GATT_ADVERT) else { return Ok(None) };
        let v = c.ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)?.get()?;
        Ok(if v.Status()? == GattCommunicationStatus::Success { Some(bytes(&v.Value()?)?) } else { None })
    };
    let result = read();
    let there = r.describe().join(", ");
    r.close();
    result.map_err(|e| format!("reading failed: {e}"))?.ok_or(format!("no announcement to read; it has: {there}"))
}

/// Connects for a transfer. The error is for a log.
pub fn connect(a: Address) -> std::result::Result<Link, String> {
    let r = Remote::open(a)?;
    let gatt = gatt_to(&r).unwrap_or_else(|e| Err(format!("subscribing failed: {e}")));
    let gatt = gatt.inspect_err(|_| r.close())?;
    Link::gatt(gatt, true).map_err(|e| format!("no answer to the connection request: {e:?}"))
}

fn gatt_to(r: &Remote) -> Result<std::result::Result<Gatt, String>> {
    let (Some(to), Some(from)) = (r.find(GATT_WRITE), r.find(GATT_INDICATE)) else {
        return Ok(Err(format!("it takes no connections; it has: {}", r.describe().join(", "))));
    };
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

    let (to, from) = (to.clone(), from.clone());
    let (device, service) = (r.device.clone(), r.service.clone());
    Ok(Ok(Gatt {
        send: Box::new(move |p| {
            let write = || to.WriteValueWithOptionAsync(&buffer(p)?, GattWriteOption::WriteWithResponse)?.get();
            write().is_ok_and(|s| s == GattCommunicationStatus::Success)
        }),
        packets,
        max_packet,
        close: Arc::new(move || {
            *lock(&tx) = None;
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
    open: Open,
    _characteristics: Vec<GattLocalCharacteristic>,
}

impl Host {
    /// `advert` is from `Hub::bluetooth_advert(0)`. `connected` runs on a thread of its own.
    pub fn start(
        advert: &BleAdvert,
        connected: impl Fn(Link) + Send + Sync + 'static,
        log: fn(String),
    ) -> std::result::Result<Self, String> {
        Self::make(advert, Arc::new(connected), log).unwrap_or_else(|e| Err(format!("announcing failed: {e}")))
    }

    fn make(
        advert: &BleAdvert,
        connected: Arc<dyn Fn(Link) + Send + Sync>,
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

        let params = GattServiceProviderAdvertisingParameters::new()?;
        params.SetIsDiscoverable(true)?;
        params.SetIsConnectable(true)?;
        params.SetServiceData(&buffer(&advert.header)?)?;
        provider.StartAdvertisingWithParameters(&params)?;
        let until = Instant::now() + Duration::from_secs(2);
        while provider.AdvertisementStatus()?.0 < 2 && Instant::now() < until {
            thread::sleep(Duration::from_millis(50));
        }
        log(format!("announcing: {:?}", provider.AdvertisementStatus()?));
        Ok(Ok(Self { provider, open, _characteristics: vec![full, from, to] }))
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.provider.StopAdvertising();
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
    Ok(Some(Gatt {
        max_packet: usize::from(session.MaxPduSize()?).saturating_sub(ATT),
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
