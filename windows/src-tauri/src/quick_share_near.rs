//! Quick Share for devices that share no Wi-Fi: which ones Bluetooth hears, being heard, and the
//! way to them. The Bluetooth and Wi-Fi calls are in `quick_share_ble.rs` and `quick_share_wifi.rs`;
//! on other systems than Windows this does nothing.

use quickshare::{DeviceType, Nearby, NearbyBluetooth};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub use imp::{failed_for_radio, log, on_wifi, radio_on, way, Finder, Host};

/// A device that isn't heard for this long is gone.
const FORGET: Duration = Duration::from_secs(20);
const ASK_AGAIN: Duration = Duration::from_secs(6);
const MOST_ASKS: u32 = 3;
/// In dBm. Weaker than this, a connection rarely works.
const WEAKEST: i16 = -88;
/// What phones are called that give no name over Bluetooth, only "Android-" and a random number.
const NAMELESS: &str = "Android phone";

/// Who announces this PC while it receives: Quick Share, or TerraLink's own beacon, without which no
/// phone or Mac finds it to exchange messages. Not every adapter can do both at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
enum Turn {
    /// Both at once.
    Together,
    QuickShare,
    Beacon,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Turn {
    /// The beacon's turn is longer than the 5.1 s in which a phone listens once.
    fn lasts(self) -> Duration {
        Duration::from_secs(match self {
            Turn::Together => 3,
            Turn::QuickShare => 10,
            Turn::Beacon => 6,
        })
    }

    /// `quick_share` and `beacon`: which of them are on air. `beacon` is None if it isn't meant to
    /// be. `busy`: Quick Share is talking to a device or uses the radio. `refused` counts for `Together`, because
    /// Windows may say no at first and start a moment later.
    fn next(self, quick_share: bool, beacon: Option<bool>, busy: bool, refused: &mut u32) -> Turn {
        match self {
            Turn::Together if quick_share && beacon != Some(false) => {
                *refused = 0;
                Turn::Together
            }
            Turn::Together => {
                *refused += 1;
                if *refused < 2 { Turn::Together } else { Turn::QuickShare }
            }
            Turn::QuickShare if busy => Turn::QuickShare,
            Turn::QuickShare => Turn::Beacon,
            Turn::Beacon => Turn::QuickShare,
        }
    }
}

/// The devices that Bluetooth hears. `A` is where one was heard, which changes now and then.
struct Tracker<A> {
    devices: HashMap<String, Heard<A>>,
    /// Devices that have to be asked who they are, by the version of their announcement.
    asks: HashMap<u32, Ask>,
}

struct Heard<A> {
    device: Nearby,
    at: A,
    last: Instant,
}

struct Ask {
    tries: u32,
    /// Not before this. None while one is going on.
    next: Option<Instant>,
    /// The id of the device that answered, or None if it's hidden.
    answer: Option<Option<String>>,
    last: Instant,
}

#[derive(Debug, PartialEq, Eq, Default)]
struct News {
    /// The list is different.
    changed: bool,
    /// Ask who this is, then call `answered`.
    ask: Option<u32>,
}

impl<A: Copy + PartialEq> Tracker<A> {
    fn new() -> Self {
        Self { devices: HashMap::new(), asks: HashMap::new() }
    }

    fn heard(&mut self, what: NearbyBluetooth, at: A, rssi: i16, now: Instant) -> News {
        let version = match what {
            NearbyBluetooth::Device { device, .. } => return News { changed: self.add(device, at, now), ask: None },
            NearbyBluetooth::Ask { version, .. } => version,
        };
        let a = self.asks.entry(version).or_insert(Ask { tries: 0, next: Some(now), answer: None, last: now });
        a.last = now;
        if let Some(answer) = &a.answer {
            if let Some(d) = answer.as_ref().and_then(|id| self.devices.get_mut(id)) {
                (d.at, d.last) = (at, now);
            }
            return News::default();
        }
        if rssi < WEAKEST || a.tries >= MOST_ASKS || a.next.is_none_or(|n| now < n) {
            return News::default();
        }
        a.tries += 1;
        a.next = None;
        News { changed: false, ask: Some(version) }
    }

    /// `answer` is None if it couldn't be asked, and Some(None) if it's hidden. True if the list is
    /// different.
    fn answered(&mut self, version: u32, at: A, answer: Option<Option<Nearby>>, now: Instant) -> bool {
        let Some(a) = self.asks.get_mut(&version) else { return false };
        a.next = Some(now + ASK_AGAIN);
        let Some(device) = answer else { return false };
        a.answer = Some(device.as_ref().map(|d| d.id.clone()));
        device.is_some_and(|d| self.add(d, at, now))
    }

    fn add(&mut self, device: Nearby, at: A, now: Instant) -> bool {
        let before = self.devices.len();
        // The same device with a new announcement.
        self.devices.retain(|id, h| *id == device.id || h.at != at);
        let gone = self.devices.len() != before;
        let old = self.devices.insert(device.id.clone(), Heard { device: device.clone(), at, last: now });
        gone || old.is_none_or(|o| o.device != device)
    }

    /// True if the list is different.
    fn tidy(&mut self, now: Instant) -> bool {
        self.asks.retain(|_, a| a.next.is_none() || now.duration_since(a.last) < FORGET);
        let before = self.devices.len();
        self.devices.retain(|_, h| now.duration_since(h.last) < FORGET);
        self.devices.len() != before
    }

    /// After a pause, in which nothing could be heard.
    fn refresh(&mut self, now: Instant) {
        self.devices.values_mut().for_each(|h| h.last = now);
        self.asks.values_mut().for_each(|a| a.last = now);
    }
}

/// A device that didn't say who it is, only what Bluetooth calls it.
fn nameless(version: u32, bluetooth_name: Option<String>) -> Nearby {
    let name = bluetooth_name.filter(|n| !n.starts_with("Android-")).unwrap_or_else(|| NAMELESS.into());
    Nearby { id: format!("bluetooth-{version:08x}"), name, kind: DeviceType::Phone, scanned: false }
}

#[cfg(not(windows))]
mod imp {
    use quickshare::{BleAdvert, ByBluetooth, Hub, Nearby};
    use std::sync::Arc;
    use tauri::AppHandle;

    #[derive(Clone, Copy)]
    pub struct Address;
    pub struct Finder;
    pub struct Host;

    impl Finder {
        pub fn start(_hub: Arc<Hub>, _changed: impl Fn() + Send + Sync + 'static) -> Option<Self> {
            // Uses what is otherwise only for Windows, so that it's checked here too.
            let _ = (super::Tracker::<Address>::tidy, super::Tracker::<Address>::refresh, super::nameless);
            None
        }
        pub fn devices(&self) -> Vec<Nearby> {
            Vec::new()
        }
        pub fn address(&self, _id: &str) -> Option<Address> {
            None
        }
        pub fn pause(&self, _on: bool) {}
    }
    impl PartialEq for Address {
        fn eq(&self, _: &Self) -> bool {
            true
        }
    }
    impl Host {
        pub fn start(_app: &AppHandle, _advert: &BleAdvert) -> Option<Self> {
            None
        }
        pub fn hide(&self) {}
    }
    pub fn way(_app: &AppHandle, _to: Address) -> Option<ByBluetooth> {
        None
    }
    pub fn on_wifi() -> bool {
        false
    }
    pub fn radio_on() -> Option<bool> {
        Some(true)
    }
    pub fn failed_for_radio() -> bool {
        false
    }
    pub fn log(line: String) {
        eprintln!("quick share: {line}");
    }
}

#[cfg(windows)]
mod imp {
    use super::{nameless, News, Tracker, Turn};
    use crate::quick_share::QuickShare;
    use crate::quick_share_ble as ble;
    use crate::quick_share_wifi::{self as wifi, Wifi};
    use quickshare::{BleAdvert, ByBluetooth, Hub, Link, Nearby, NearbyBluetooth, Network};
    use std::fs::File;
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
    use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
    use std::thread;
    use std::time::{Duration, Instant};
    use tauri::{AppHandle, Manager};

    pub use ble::Address;
    pub use wifi::{failed_for_radio, on_wifi, radio_on};

    fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Into quick-share.log in the data folder, which starts anew with the app. It stays on this PC.
    pub fn log(line: String) {
        static LOG: OnceLock<(Instant, Mutex<Option<File>>)> = OnceLock::new();
        let (start, file) = LOG.get_or_init(|| {
            let mut file = File::create(crate::system::data_dir().join("quick-share.log")).ok();
            if let Some(f) = &mut file {
                let _ = writeln!(f, "TerraLink {}, Quick Share. Times in seconds.", env!("CARGO_PKG_VERSION"));
            }
            (Instant::now(), Mutex::new(file))
        });
        if let Some(f) = lock(file).as_mut() {
            let _ = writeln!(f, "{:8.2}  {line}", start.elapsed().as_secs_f32());
        }
    }

    fn bluetooth() -> bool {
        let b = crate::ble::state();
        b.available && b.on
    }

    /// Looks for devices until dropped.
    pub struct Finder {
        inner: Arc<Inner>,
        scanner: Mutex<Option<ble::Scanner>>,
    }

    struct Inner {
        hub: Arc<Hub>,
        tracker: Mutex<Tracker<Address>>,
        asks: Sender<(u32, Address)>,
        changed: Box<dyn Fn() + Send + Sync>,
        paused: AtomicBool,
        over: AtomicBool,
    }

    impl Finder {
        /// None if Bluetooth is off or missing. `changed`: the list is different.
        pub fn start(hub: Arc<Hub>, changed: impl Fn() + Send + Sync + 'static) -> Option<Self> {
            if !bluetooth() {
                return None;
            }
            let (asks, to_ask) = channel();
            let inner = Arc::new(Inner {
                hub,
                tracker: Mutex::new(Tracker::new()),
                asks,
                changed: Box::new(changed),
                paused: AtomicBool::new(false),
                over: AtomicBool::new(false),
            });
            let asker = inner.clone();
            thread::Builder::new()
                .name("quickshare-ask".into())
                .spawn(move || loop {
                    let next = to_ask.recv_timeout(Duration::from_secs(2));
                    if asker.over.load(Ordering::SeqCst) {
                        return;
                    }
                    match next {
                        Ok((version, at)) => asker.ask(version, at),
                        Err(RecvTimeoutError::Timeout) => asker.tidy(),
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                })
                .ok()?;
            let finder = Self { inner, scanner: Mutex::default() };
            finder.pause(false);
            Some(finder)
        }

        pub fn devices(&self) -> Vec<Nearby> {
            lock(&self.inner.tracker).devices.values().map(|h| h.device.clone()).collect()
        }

        pub fn address(&self, id: &str) -> Option<Address> {
            lock(&self.inner.tracker).devices.get(id).map(|h| h.at)
        }

        /// Listening takes time from a transfer, which uses the same radio.
        pub fn pause(&self, on: bool) {
            let mut scanner = lock(&self.scanner);
            self.inner.paused.store(on, Ordering::SeqCst);
            if on {
                *scanner = None;
            } else if scanner.is_none() {
                lock(&self.inner.tracker).refresh(Instant::now());
                let heard = self.inner.clone();
                match ble::Scanner::start(move |at, data, rssi| heard.heard(at, &data, rssi)) {
                    Ok(s) => *scanner = Some(s),
                    Err(e) => log(format!("searching by Bluetooth failed: {e}")),
                }
            }
        }
    }

    impl Drop for Finder {
        fn drop(&mut self) {
            self.inner.over.store(true, Ordering::SeqCst);
        }
    }

    impl Inner {
        fn tell(&self, changed: bool) {
            if changed && !self.over.load(Ordering::SeqCst) {
                (self.changed)();
            }
        }

        fn heard(&self, at: Address, data: &[u8], rssi: i16) {
            if self.over.load(Ordering::SeqCst) {
                return;
            }
            // Others are hidden, or are this PC.
            let Some(what) = self.hub.nearby_gatt(data) else { return };
            let version = match &what {
                NearbyBluetooth::Ask { version, .. } => *version,
                NearbyBluetooth::Device { .. } => quickshare::advert_version(data),
            };
            let at = Address { version, ..at };
            let News { changed, ask } = lock(&self.tracker).heard(what, at, rssi, Instant::now());
            if let Some(version) = ask {
                let _ = self.asks.send((version, at));
            }
            self.tell(changed);
        }

        fn ask(&self, version: u32, at: Address) {
            let answer = if self.paused.load(Ordering::SeqCst) {
                None
            } else {
                match ble::ask(at, log) {
                    Ok(a) => Some(match a.advert.as_deref().map(|d| self.hub.nearby_gatt(d)) {
                        Some(Some(NearbyBluetooth::Device { device, .. })) => Some(device),
                        Some(_) => None,
                        None => Some(nameless(version, a.bluetooth_name)),
                    }),
                    Err(e) => {
                        log(format!("a device didn't say who it is: {e}"));
                        None
                    }
                }
            };
            let changed = lock(&self.tracker).answered(version, at, answer, Instant::now());
            self.tell(changed);
        }

        fn tidy(&self) {
            if !self.paused.load(Ordering::SeqCst) {
                let changed = lock(&self.tracker).tidy(Instant::now());
                self.tell(changed);
            }
        }
    }

    /// During a transfer that starts over Bluetooth, nothing else uses the radio.
    struct Quiet {
        app: AppHandle,
        _beacon: crate::ble::Quiet,
    }

    impl Quiet {
        fn new(app: &AppHandle) -> Self {
            app.state::<QuickShare>().pause_search(true);
            Self { app: app.clone(), _beacon: crate::ble::quiet(true) }
        }
    }

    impl Drop for Quiet {
        fn drop(&mut self) {
            self.app.state::<QuickShare>().pause_search(false);
        }
    }

    /// How `Hub::send` reaches a device that Bluetooth heard.
    pub fn way(app: &AppHandle, to: Address) -> Option<ByBluetooth> {
        let network: Arc<dyn Network> = Wifi::new(log, Box::new(Quiet::new(app)));
        let open = move || {
            (0..2).find_map(|_| {
                ble::connect(to, log).inspect_err(|e| log(format!("connecting by Bluetooth failed: {e}"))).ok()
            })
        };
        Some((Box::new(open), network))
    }

    /// Lets other devices find this PC by Bluetooth, until dropped. That also ends a transfer that
    /// is still on Bluetooth.
    pub struct Host {
        host: Arc<ble::Host>,
        /// Ends the turns.
        turns: Mutex<Option<(Sender<()>, thread::JoinHandle<()>)>>,
        /// No beacon from `hide` until the transfer is over.
        hidden: Mutex<Option<crate::ble::Quiet>>,
    }

    /// Whether this PC has shown that it can't announce both at once. It isn't tried again then.
    static APART: AtomicBool = AtomicBool::new(false);

    impl Host {
        /// Takes some seconds. None if it doesn't work on this PC, or Bluetooth is off.
        pub fn start(app: &AppHandle, advert: &BleAdvert) -> Option<Self> {
            if !bluetooth() {
                return None;
            }
            let app = app.clone();
            let connected: Arc<dyn Fn(Link) + Send + Sync> = Arc::new(move |link| {
                log("a device connected over Bluetooth".into());
                app.state::<QuickShare>().accept_bluetooth(link, || Wifi::new(log, Box::new(Quiet::new(&app))));
            });
            // First, or Windows refuses for as long as both want to announce: 11 s were lost that way.
            let beacon = crate::ble::quiet(false);
            match ble::Host::start(advert, connected, log) {
                Ok(host) => {
                    let host = Arc::new(host);
                    let (stop, stopped) = channel();
                    let of = host.clone();
                    let turns = thread::spawn(move || take_turns(&of, beacon, &stopped));
                    Some(Self { host, turns: Mutex::new(Some((stop, turns))), hidden: Mutex::new(None) })
                }
                Err(e) => {
                    log(e);
                    None
                }
            }
        }

        /// Nobody new finds this PC, but a transfer goes on.
        pub fn hide(&self) {
            let quiet = crate::ble::quiet(false);
            self.end_turns();
            lock(&self.hidden).get_or_insert(quiet);
            self.host.hide();
        }

        fn end_turns(&self) {
            if let Some((stop, turns)) = lock(&self.turns).take() {
                drop(stop);
                let _ = turns.join();
            }
        }
    }

    impl Drop for Host {
        fn drop(&mut self) {
            // Off air before the beacon is back, or Windows may refuse that.
            self.hide();
        }
    }

    /// Until `stopped`: TerraLink's beacon beside Quick Share's announcement or, where Windows
    /// refuses one of them, in turns with it.
    fn take_turns(host: &ble::Host, quiet: crate::ble::Quiet, stopped: &Receiver<()>) {
        let say = |s: &str| {
            log(s.into());
            crate::ble_links::log(s.into());
        };
        let (mut quiet, mut refused) = (Some(quiet), 0);
        let mut turn = if APART.load(Ordering::SeqCst) { Turn::QuickShare } else { Turn::Together };
        crate::ble::share(true);
        if turn == Turn::Together {
            say("beacon and Quick Share: trying both");
        }
        loop {
            match turn {
                Turn::Together => quiet = None,
                Turn::QuickShare => {
                    quiet.get_or_insert_with(|| crate::ble::quiet(false));
                    if let Err(e) = host.show() {
                        log(format!("not announced again: {e}"));
                    }
                }
                Turn::Beacon => {
                    host.hide();
                    quiet = None;
                }
            }
            if !matches!(stopped.recv_timeout(turn.lasts()), Err(RecvTimeoutError::Timeout)) {
                break;
            }
            let (on_air, beacon) = (host.on_air(), crate::ble::beacon());
            let next = turn.next(on_air, beacon, host.busy() || crate::ble::quiets() > 1, &mut refused);
            if turn == Turn::Together && next != turn {
                say(&format!("beacon and Quick Share take turns: beacon {beacon:?}, Quick Share {on_air}"));
                APART.store(true, Ordering::SeqCst);
            } else if turn == Turn::Beacon && beacon == Some(false) {
                crate::ble_links::log("no beacon in its turn".into());
            }
            turn = next;
        }
        crate::ble::share(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str) -> Nearby {
        Nearby { id: id.into(), name: id.into(), kind: DeviceType::Phone, scanned: false }
    }

    fn header(version: u32) -> NearbyBluetooth {
        NearbyBluetooth::Ask { psm: 0, version }
    }

    #[test]
    fn announces_both_where_windows_can() {
        let mut refused = 0;
        // "No" at first doesn't count, nor does a beacon that isn't meant to be on air.
        for (beacon, quick_share) in [(Some(false), true), (Some(true), true), (Some(true), false), (None, true)] {
            assert_eq!(Turn::Together.next(quick_share, beacon, false, &mut refused), Turn::Together);
        }
        assert_eq!(Turn::Together.next(true, Some(false), false, &mut refused), Turn::Together);
        assert_eq!(Turn::Together.next(true, Some(false), false, &mut refused), Turn::QuickShare);
    }

    #[test]
    fn takes_turns_where_it_cannot() {
        let mut refused = 2;
        assert_eq!(Turn::QuickShare.next(true, None, false, &mut refused), Turn::Beacon);
        assert_eq!(Turn::Beacon.next(false, Some(true), false, &mut refused), Turn::QuickShare);
        // Going off air would end a connection.
        assert_eq!(Turn::QuickShare.next(true, None, true, &mut refused), Turn::QuickShare);
    }

    #[test]
    fn asks_each_device_once() {
        let (mut t, now) = (Tracker::new(), Instant::now());
        assert_eq!(t.heard(header(7), 1, -60, now), News { changed: false, ask: Some(7) });
        // While it's being asked, and afterwards.
        assert_eq!(t.heard(header(7), 1, -60, now), News::default());
        assert!(t.answered(7, 1, Some(Some(device("a"))), now));
        assert_eq!(t.heard(header(7), 2, -60, now), News::default());
        assert_eq!(t.devices["a"].at, 2, "its address changed");
    }

    #[test]
    fn asks_again_after_a_failure_but_not_for_ever() {
        let (mut t, mut now) = (Tracker::new(), Instant::now());
        assert_eq!(t.heard(header(7), 1, -95, now).ask, None, "too far away");
        for _ in 0..MOST_ASKS {
            assert_eq!(t.heard(header(7), 1, -60, now).ask, Some(7));
            assert!(!t.answered(7, 1, None, now));
            assert_eq!(t.heard(header(7), 1, -60, now).ask, None, "too soon");
            now += ASK_AGAIN;
        }
        assert_eq!(t.heard(header(7), 1, -60, now).ask, None);
    }

    #[test]
    fn hidden_devices_stay_hidden() {
        let (mut t, now) = (Tracker::new(), Instant::now());
        t.heard(header(7), 1, -60, now);
        assert!(!t.answered(7, 1, Some(None), now));
        assert_eq!(t.heard(header(7), 1, -60, now + ASK_AGAIN), News::default());
        assert!(t.devices.is_empty());
    }

    #[test]
    fn a_new_announcement_replaces_the_old_one() {
        let (mut t, now) = (Tracker::new(), Instant::now());
        for v in [7, 8] {
            t.heard(header(v), 1, -60, now);
            assert!(t.answered(v, 1, Some(Some(nameless(v, Some("Android-1234".into())))), now));
        }
        assert_eq!(t.devices.keys().collect::<Vec<_>>(), ["bluetooth-00000008"]);
        assert_eq!(t.devices["bluetooth-00000008"].device.name, NAMELESS);
        assert_eq!(nameless(1, Some("Galaxy S9".into())).name, "Galaxy S9");
    }

    #[test]
    fn forgets_devices_that_are_gone() {
        let (mut t, now) = (Tracker::new(), Instant::now());
        let what = || NearbyBluetooth::Device { device: device("a"), psm: 0 };
        assert!(t.heard(what(), 1, -60, now).changed);
        assert!(!t.heard(what(), 1, -60, now).changed);
        assert!(!t.tidy(now + FORGET / 2));
        t.refresh(now + FORGET);
        assert!(!t.tidy(now + FORGET));
        assert!(t.tidy(now + 2 * FORGET));
        assert!(t.devices.is_empty());
    }
}
