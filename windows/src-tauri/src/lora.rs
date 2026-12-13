//! A LoRa radio running the open Meshtastic firmware, connected over Bluetooth (GATT), as on the
//! Mac (`LoraRadio.swift`). This only moves the radio's client-API messages: ToRadio writes from
//! the core, and FromRadio values read until empty after every write and every FromNum
//! notification. The core speaks the API and carries TerraLink frames on the radio's LoRa mesh.
//!
//! One worker thread runs every GATT operation in turn. The chosen radio is remembered (by its
//! Bluetooth address) and reconnected whenever it is in range. When the radio asks for a PIN,
//! the UI asks the user and hands it back with `provide_pin`.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    /// Bluetooth address, as 12 hex digits.
    pub address: String,
    pub name: String,
    pub rssi: i16,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LoraState {
    /// "none", "connecting", "connected" or "waiting".
    pub phase: String,
    pub name: String,
    pub detail: String,
    pub scanning: bool,
    pub found: Vec<Found>,
    /// The radio is waiting for its pairing PIN.
    pub pin_needed: bool,
}

pub use imp::{connect, forget, provide_pin, scan, start, state, stop};

#[cfg(not(windows))]
mod imp {
    use super::LoraState;
    use tauri::AppHandle;

    pub fn start(_app: &AppHandle) {}
    pub fn stop() {}
    pub fn scan() {}
    pub fn connect(_address: String, _name: String) {}
    pub fn forget() {}
    pub fn provide_pin(_pin: Option<String>) {}
    pub fn state() -> LoraState {
        LoraState { phase: "none".into(), detail: "LoRa radios need Windows".into(), ..Default::default() }
    }
}

#[cfg(windows)]
mod imp {
    use super::{Found, LoraState};
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use tauri::{AppHandle, Emitter};
    use terralink_core::RadioDelegate;
    use windows::core::{IInspectable, GUID, HSTRING};
    use windows::Devices::Bluetooth::Advertisement::{
        BluetoothLEAdvertisementFilter, BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
        BluetoothLEScanningMode,
    };
    use windows::Devices::Bluetooth::GenericAttributeProfile::{
        GattCharacteristic, GattClientCharacteristicConfigurationDescriptorValue, GattCommunicationStatus,
        GattValueChangedEventArgs, GattWriteOption,
    };
    use windows::Devices::Bluetooth::{BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice};
    use windows::Devices::Enumeration::{
        DeviceInformationCustomPairing, DevicePairingKinds, DevicePairingRequestedEventArgs, DevicePairingResultStatus,
    };
    use windows::Foundation::TypedEventHandler;
    use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};

    const SERVICE: GUID = GUID::from_u128(0x6ba1b218_15a8_461f_9fa8_5dcae273eafd);
    const TO_RADIO: GUID = GUID::from_u128(0xf75c76d2_129e_4dad_a1dd_7866124401e7);
    const FROM_RADIO: GUID = GUID::from_u128(0x2c55e69e_4993_11ed_b878_0242ac120002);
    const FROM_NUM: GUID = GUID::from_u128(0xed9da18c_a800_4f66_a670_aa7547e34453);
    /// ToRadio writes queued before more are refused (the core's outbox retries).
    const WRITE_QUEUE_LIMIT: usize = 64;
    const SCAN_TIME: Duration = Duration::from_secs(12);
    const RETRY: Duration = Duration::from_secs(15);
    const PIN_WAIT: Duration = Duration::from_secs(120);

    enum Cmd {
        Start,
        Stop,
        Scan,
        Connect(u64, String),
        Forget,
        Write(u32, Vec<u8>),
        FromNum,
        Lost,
    }

    static APP: OnceLock<AppHandle> = OnceLock::new();
    static TX: OnceLock<Mutex<Sender<Cmd>>> = OnceLock::new();
    static STATE: Mutex<Option<LoraState>> = Mutex::new(None);
    /// Writes accepted from the core and not yet sent.
    static QUEUED: AtomicUsize = AtomicUsize::new(0);
    /// The attached radio's id (0 = none).
    static ATTACHED: AtomicU32 = AtomicU32::new(0);
    /// Where a waiting pairing request takes its PIN from.
    static PIN: Mutex<Option<Sender<Option<String>>>> = Mutex::new(None);

    /// Takes `n` off the queued count, never below zero.
    fn dequeued(n: usize) {
        let mut q = QUEUED.load(Ordering::SeqCst);
        while let Err(now) = QUEUED.compare_exchange(q, q.saturating_sub(n), Ordering::SeqCst, Ordering::SeqCst) {
            q = now;
        }
    }

    fn send(cmd: Cmd) {
        if let Some(tx) = TX.get() {
            let _ = tx.lock().unwrap().send(cmd);
        }
    }

    fn update(f: impl FnOnce(&mut LoraState)) {
        let mut g = STATE.lock().unwrap();
        let s = g.get_or_insert_with(|| LoraState { phase: "none".into(), ..Default::default() });
        f(s);
        if let Some(app) = APP.get() {
            let _ = app.emit("lora", s.clone());
        }
    }

    fn publish(phase: &str, name: &str, detail: &str) {
        update(|s| {
            s.phase = phase.into();
            s.name = name.into();
            s.detail = detail.into();
        });
    }

    pub fn state() -> LoraState {
        STATE.lock().unwrap().clone().unwrap_or(LoraState { phase: "none".into(), ..Default::default() })
    }

    struct Delegate;

    impl RadioDelegate for Delegate {
        fn write_to_radio(&self, radio_id: u32, data: Vec<u8>) -> bool {
            if ATTACHED.load(Ordering::SeqCst) != radio_id {
                return true; // that radio is gone; the core will hear it detached
            }
            if QUEUED.fetch_add(1, Ordering::SeqCst) >= WRITE_QUEUE_LIMIT {
                dequeued(1);
                return false;
            }
            send(Cmd::Write(radio_id, data));
            true
        }
    }

    /// The node started: register with the core and reconnect the remembered radio.
    pub fn start(app: &AppHandle) {
        if APP.set(app.clone()).is_ok() {
            let (tx, rx) = channel();
            let _ = TX.set(Mutex::new(tx));
            terralink_core::set_radio_delegate(Box::new(Delegate));
            std::thread::Builder::new()
                .name("terralink-lora".into())
                .spawn(move || Worker::new(rx).run())
                .expect("lora thread");
        }
        send(Cmd::Start);
    }

    pub fn stop() {
        send(Cmd::Stop);
    }
    pub fn scan() {
        send(Cmd::Scan);
    }
    pub fn forget() {
        send(Cmd::Forget);
    }
    pub fn connect(address: String, name: String) {
        if let Ok(a) = u64::from_str_radix(&address, 16) {
            send(Cmd::Connect(a, name));
        }
    }
    pub fn provide_pin(pin: Option<String>) {
        if let Some(tx) = PIN.lock().unwrap().take() {
            let _ = tx.send(pin);
        }
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Saved {
        address: String,
        name: String,
    }

    fn saved_path() -> PathBuf {
        crate::system::data_dir().join("lora.json")
    }

    fn load_saved() -> Option<(u64, String)> {
        let s: Saved = serde_json::from_slice(&std::fs::read(saved_path()).ok()?).ok()?;
        Some((u64::from_str_radix(&s.address, 16).ok()?, s.name))
    }

    fn save(address: u64, name: &str) {
        let s = Saved { address: format!("{address:012x}"), name: name.into() };
        if let Ok(bytes) = serde_json::to_vec(&s) {
            let _ = std::fs::write(saved_path(), bytes);
        }
    }

    struct Link {
        device: BluetoothLEDevice,
        to: GattCharacteristic,
        from: GattCharacteristic,
        id: u32,
    }

    struct Worker {
        rx: Receiver<Cmd>,
        running: bool,
        wanted: Option<(u64, String)>,
        link: Option<Link>,
        writes: VecDeque<Vec<u8>>,
        read_pending: bool,
        next_id: u32,
        retry_at: Option<Instant>,
        watcher: Option<BluetoothLEAdvertisementWatcher>,
        scan_until: Option<Instant>,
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

    /// Why a connection attempt stopped: try again later, or give up on this device.
    enum Failure {
        Retry(String),
        NotMeshtastic,
    }

    impl Worker {
        fn new(rx: Receiver<Cmd>) -> Self {
            Worker {
                rx,
                running: false,
                wanted: None,
                link: None,
                writes: VecDeque::new(),
                read_pending: false,
                next_id: 1,
                retry_at: None,
                watcher: None,
                scan_until: None,
            }
        }

        fn run(mut self) {
            loop {
                match self.rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(cmd) => self.handle(cmd),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                if self.scan_until.is_some_and(|t| Instant::now() >= t) {
                    self.stop_scan();
                }
                if self.running && self.link.is_none() && self.wanted.is_some()
                    && self.retry_at.is_some_and(|t| Instant::now() >= t)
                {
                    self.open();
                }
                self.pump();
            }
        }

        fn name(&self) -> String {
            self.wanted.as_ref().map(|w| w.1.clone()).unwrap_or_default()
        }

        fn handle(&mut self, cmd: Cmd) {
            match cmd {
                Cmd::Start => {
                    self.running = true;
                    if self.wanted.is_none() {
                        self.wanted = load_saved();
                    }
                    if self.link.is_none() && self.wanted.is_some() {
                        self.open();
                    }
                }
                Cmd::Stop => {
                    self.running = false;
                    self.close();
                    self.stop_scan();
                    publish("none", "", "");
                }
                Cmd::Scan => self.start_scan(),
                Cmd::Connect(address, name) => {
                    self.stop_scan();
                    if self.link.is_some() && self.wanted.as_ref().map(|w| w.0) == Some(address) {
                        return;
                    }
                    self.close();
                    save(address, &name);
                    self.wanted = Some((address, name));
                    self.open();
                }
                Cmd::Forget => {
                    let _ = std::fs::remove_file(saved_path());
                    self.wanted = None;
                    self.close();
                    publish("none", "", "");
                }
                Cmd::Write(id, data) => {
                    if self.link.as_ref().map(|l| l.id) == Some(id) {
                        self.writes.push_back(data);
                    } else {
                        dequeued(1);
                    }
                }
                Cmd::FromNum => self.read_pending = true,
                Cmd::Lost => {
                    if self.link.is_some() {
                        self.close();
                        if self.running && self.wanted.is_some() {
                            publish("waiting", &self.name(), "Out of range: reconnecting when it is back");
                            self.retry_at = Some(Instant::now() + Duration::from_secs(3));
                        }
                    }
                }
            }
        }

        /// Forgets the connection and tells the core the radio is gone.
        fn close(&mut self) {
            if let Some(l) = self.link.take() {
                ATTACHED.store(0, Ordering::SeqCst);
                terralink_core::radio_detached(l.id);
                let _ = l.device.Close();
            }
            dequeued(self.writes.len());
            self.writes.clear();
            self.read_pending = false;
            self.retry_at = None;
        }

        fn open(&mut self) {
            let Some((address, name)) = self.wanted.clone() else { return };
            if !self.running {
                return;
            }
            publish("connecting", &name, "");
            match self.attach(address) {
                Ok(link) => {
                    ATTACHED.store(link.id, Ordering::SeqCst);
                    let id = link.id;
                    self.link = Some(link);
                    self.retry_at = None;
                    publish("connected", &name, "");
                    // The core starts the configuration download.
                    terralink_core::radio_attached(id, name);
                }
                Err(Failure::Retry(detail)) => {
                    publish("waiting", &name, &detail);
                    self.retry_at = Some(Instant::now() + RETRY);
                }
                Err(Failure::NotMeshtastic) => {
                    self.wanted = None;
                    let _ = std::fs::remove_file(saved_path());
                    publish("none", "", "This device isn't a Meshtastic radio");
                }
            }
        }

        fn attach(&mut self, address: u64) -> Result<Link, Failure> {
            let away = || Failure::Retry("Out of range: reconnecting when it is back".into());
            let device = BluetoothLEDevice::FromBluetoothAddressAsync(address)
                .and_then(|op| op.get())
                .map_err(|_| Failure::Retry("Radio not found: is it on and nearby?".into()))?;
            let services = device
                .GetGattServicesForUuidWithCacheModeAsync(SERVICE, BluetoothCacheMode::Uncached)
                .and_then(|op| op.get())
                .map_err(|_| away())?;
            if services.Status().map_err(|_| away())? != GattCommunicationStatus::Success {
                return Err(away());
            }
            let service = services.Services().and_then(|s| s.GetAt(0)).map_err(|_| Failure::NotMeshtastic)?;
            let char_of = |uuid: GUID| -> Result<GattCharacteristic, Failure> {
                let r = service
                    .GetCharacteristicsForUuidWithCacheModeAsync(uuid, BluetoothCacheMode::Uncached)
                    .and_then(|op| op.get())
                    .map_err(|_| away())?;
                r.Characteristics().and_then(|c| c.GetAt(0)).map_err(|_| Failure::NotMeshtastic)
            };
            let to = char_of(TO_RADIO)?;
            let from = char_of(FROM_RADIO)?;
            let num = char_of(FROM_NUM)?;

            num.ValueChanged(&TypedEventHandler::<GattCharacteristic, GattValueChangedEventArgs>::new(|_, _| {
                send(Cmd::FromNum);
                Ok(())
            }))
            .map_err(|_| away())?;
            let subscribe = || {
                num.WriteClientCharacteristicConfigurationDescriptorAsync(
                    GattClientCharacteristicConfigurationDescriptorValue::Notify,
                )
                .and_then(|op| op.get())
                .ok()
                    == Some(GattCommunicationStatus::Success)
            };
            if !subscribe() {
                // Usually the radio wants pairing first (its PIN is on its screen, or 123456).
                if !pair(&device) || !subscribe() {
                    return Err(Failure::Retry(
                        "Pairing needed: enter the PIN shown on the radio (or 123456) when asked".into(),
                    ));
                }
            }
            device
                .ConnectionStatusChanged(&TypedEventHandler::<BluetoothLEDevice, IInspectable>::new(|d, _| {
                    if d.as_ref().and_then(|d| d.ConnectionStatus().ok()) == Some(BluetoothConnectionStatus::Disconnected) {
                        send(Cmd::Lost);
                    }
                    Ok(())
                }))
                .map_err(|_| away())?;
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1).max(1);
            Ok(Link { device, to, from, id })
        }

        /// Reads FromRadio until empty first (the radio is waiting on us), then the next write.
        fn pump(&mut self) {
            loop {
                while let Ok(cmd) = self.rx.try_recv() {
                    self.handle(cmd);
                }
                let Some(link) = self.link.as_ref() else { return };
                if self.read_pending {
                    let value = link
                        .from
                        .ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)
                        .and_then(|op| op.get())
                        .and_then(|r| {
                            if r.Status()? != GattCommunicationStatus::Success {
                                return Err(windows::core::Error::from_hresult(windows::core::HRESULT(-1)));
                            }
                            bytes(&r.Value()?)
                        });
                    match value {
                        Ok(v) if !v.is_empty() => terralink_core::radio_data(link.id, v),
                        Ok(_) => self.read_pending = false,
                        Err(_) => return self.handle(Cmd::Lost),
                    }
                } else if let Some(data) = self.writes.pop_front() {
                    dequeued(1);
                    let ok = buffer(&data)
                        .and_then(|b| link.to.WriteValueWithResultAndOptionAsync(&b, GattWriteOption::WriteWithResponse))
                        .and_then(|op| op.get())
                        .and_then(|r| r.Status())
                        .ok()
                        == Some(GattCommunicationStatus::Success);
                    if !ok {
                        return self.handle(Cmd::Lost);
                    }
                    // The radio answers in FromRadio.
                    self.read_pending = true;
                } else {
                    return;
                }
            }
        }

        fn start_scan(&mut self) {
            if self.watcher.is_some() {
                return;
            }
            let made = (|| -> windows::core::Result<BluetoothLEAdvertisementWatcher> {
                let filter = BluetoothLEAdvertisementFilter::new()?;
                filter.Advertisement()?.ServiceUuids()?.Append(SERVICE)?;
                let w = BluetoothLEAdvertisementWatcher::Create(&filter)?;
                w.SetScanningMode(BluetoothLEScanningMode::Active)?;
                w.Received(&TypedEventHandler::<BluetoothLEAdvertisementWatcher, BluetoothLEAdvertisementReceivedEventArgs>::new(
                    |_, args| {
                        if let Some(a) = args.as_ref() {
                            let name = a
                                .Advertisement()
                                .and_then(|adv| adv.LocalName())
                                .map(|n| n.to_string())
                                .unwrap_or_default();
                            let f = Found {
                                address: format!("{:012x}", a.BluetoothAddress().unwrap_or(0)),
                                name: if name.is_empty() { "Meshtastic radio".into() } else { name },
                                rssi: a.RawSignalStrengthInDBm().unwrap_or(-127),
                            };
                            update(|s| {
                                // Keep a name heard earlier when a later packet has none.
                                let prev = s.found.iter().find(|x| x.address == f.address).map(|x| x.name.clone());
                                let mut f = f;
                                if f.name == "Meshtastic radio" {
                                    if let Some(p) = prev {
                                        f.name = p;
                                    }
                                }
                                s.found.retain(|x| x.address != f.address);
                                s.found.push(f);
                                s.found.sort_by_key(|f| std::cmp::Reverse(f.rssi));
                            });
                        }
                        Ok(())
                    },
                ))?;
                w.Start()?;
                Ok(w)
            })();
            match made {
                Ok(w) => {
                    self.watcher = Some(w);
                    self.scan_until = Some(Instant::now() + SCAN_TIME);
                    update(|s| {
                        s.found.clear();
                        s.scanning = true;
                    });
                }
                Err(_) => publish("none", "", "Bluetooth is off or missing"),
            }
        }

        fn stop_scan(&mut self) {
            self.scan_until = None;
            if let Some(w) = self.watcher.take() {
                let _ = w.Stop();
            }
            update(|s| s.scanning = false);
        }
    }

    /// Pairs with the radio, asking the user for its PIN when it wants one. True when paired.
    fn pair(device: &BluetoothLEDevice) -> bool {
        let result = (|| -> windows::core::Result<bool> {
            let pairing = device.DeviceInformation()?.Pairing()?;
            if pairing.IsPaired()? {
                return Ok(true);
            }
            let custom = pairing.Custom()?;
            let token = custom.PairingRequested(&TypedEventHandler::<DeviceInformationCustomPairing, DevicePairingRequestedEventArgs>::new(
                |_, args| {
                    let Some(args) = args.as_ref() else { return Ok(()) };
                    let kind = args.PairingKind()?;
                    if kind == DevicePairingKinds::ProvidePin {
                        let deferral = args.GetDeferral()?;
                        let (tx, rx) = channel();
                        *PIN.lock().unwrap() = Some(tx);
                        update(|s| s.pin_needed = true);
                        let pin = rx.recv_timeout(PIN_WAIT).ok().flatten();
                        update(|s| s.pin_needed = false);
                        if let Some(p) = pin.filter(|p| !p.trim().is_empty()) {
                            args.AcceptWithPin(&HSTRING::from(p.trim()))?;
                        }
                        deferral.Complete()?;
                    } else {
                        args.Accept()?;
                    }
                    Ok(())
                },
            ))?;
            let kinds = DevicePairingKinds::ConfirmOnly | DevicePairingKinds::ProvidePin | DevicePairingKinds::ConfirmPinMatch;
            let status = custom.PairAsync(kinds)?.get()?.Status()?;
            let _ = custom.RemovePairingRequested(token);
            Ok(status == DevicePairingResultStatus::Paired || status == DevicePairingResultStatus::AlreadyPaired)
        })();
        result.unwrap_or(false)
    }
}
