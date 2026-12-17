//! From Bluetooth to Wi-Fi in the middle of a connection. The receiving device offers a network
//! and the sending one joins it, the way google/nearby does it (bwu_manager.cc). The app makes
//! and joins the network itself, through `Network`.

use crate::{
    proto::*,
    wire::{read_frame, write_frame, Link, MAX_PLAIN_FRAME},
};
use prost::Message;
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{channel, Receiver, Sender},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

/// Files up to this size in total stay on Bluetooth: quicker than changing networks. Phones manage
/// as little as 20 KB/s there.
pub(crate) const SMALL: u64 = 128 << 10;
/// Up to this size they go over Bluetooth if there is no other way.
pub(crate) const BEARABLE: u64 = 1 << 20;
/// How long such files wait for a network before they start.
const SHORT_PATIENCE: Duration = Duration::from_secs(12);
/// How long the devices get to find a network once the files are accepted.
pub(crate) const PATIENCE: Duration = Duration::from_secs(30);

/// How long the sending device gets to offer a network after being asked for one.
pub(crate) const REPLY: Duration = Duration::from_secs(10);
const HELLO: Duration = Duration::from_secs(5);

/// A temporary Wi-Fi network that one of the two devices makes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiNetwork {
    /// A Wi-Fi Direct group. Otherwise an ordinary hotspot.
    pub direct: bool,
    pub ssid: String,
    pub password: String,
    /// In MHz; 0 if unknown.
    pub frequency: i32,
    /// The address of the device that made it.
    pub gateway: Ipv4Addr,
}

/// What an app does for a transfer that starts without a shared Wi-Fi. All of it may block, but
/// for no more than 20 seconds.
pub trait Network: Send + Sync {
    /// Makes a network of its own, as a Wi-Fi Direct group.
    fn create(&self) -> Option<WifiNetwork>;
    /// Joins the other device's network and connects to its gateway.
    fn join(&self, network: &WifiNetwork, port: u16) -> Option<TcpStream>;
    /// Removes or leaves the network, and ends a `create` or `join` in progress. Called once
    /// after each connection that started over Bluetooth, whether it got that far or not.
    fn close(&self);
    /// Whether the other device should make the network, if it can. Then this one joins.
    fn prefers_joining(&self) -> bool {
        false
    }
    /// Where this device can join a network, as frequencies in MHz. Empty if unknown.
    fn channels(&self) -> Vec<i32> {
        Vec::new()
    }
    /// What a phone does, to test against.
    #[cfg(test)]
    fn leaves_crypto_to_network(&self) -> bool {
        false
    }
}

/// What the other threads report to the connection.
pub(crate) enum Step {
    /// Our network is ready: offer it, one way at a time until one suits the other device.
    Offer(Vec<UpgradePath>),
    /// Connected over Wi-Fi.
    Ready(Link, Crypto),
    Failed,
}

/// Whether the connection over Wi-Fi goes on being encrypted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Crypto {
    Kept,
    /// Android's own Quick Share insists on this for a network it makes, and leaves the encryption
    /// to the network, whose password came over the encrypted connection. We never offer it.
    LeftToNetwork,
}

/// The change of network of one connection.
pub(crate) struct Switch {
    network: Arc<dyn Network>,
    /// The id the sending device gave itself.
    sender_id: String,
    /// The id of this device.
    own_id: String,
    /// When this device, receiving, asked the sending one to make the network.
    pub asked: Option<Instant>,
    /// What to offer if nothing comes of that: kinds of network, and of Wi-Fi Direct.
    instead: (Vec<i32>, Vec<i32>),
    /// Whether this device is the sending one.
    sending: bool,
    over: Arc<AtomicBool>,
    tx: Sender<Step>,
    pub steps: Receiver<Step>,
    /// Kinds of network not offered yet.
    pub offers: Vec<UpgradePath>,
    pub working: bool,
    pub done: bool,
    /// The files are small enough to go on without a network.
    pub optional: bool,
    /// The offer or request being tried, to answer if it fails.
    pub trying: Option<UpgradePath>,
}

impl Drop for Switch {
    fn drop(&mut self) {
        self.over.store(true, Ordering::SeqCst);
        self.network.close();
    }
}

/// What the sending device can join. Not the Wi-Fi it may be on already: if the devices could reach
/// each other there, they would have met there.
pub(crate) fn mediums(total: u64, gatt: bool) -> Vec<i32> {
    let mut m = vec![if gatt { medium::BLE } else { medium::BLE_L2CAP }];
    if total > SMALL {
        m.extend([medium::WIFI_DIRECT, medium::WIFI_HOTSPOT]);
    }
    m
}

impl Switch {
    pub fn new(network: Arc<dyn Network>, sender_id: String, own_id: String, sending: bool) -> Self {
        let (tx, steps) = channel();
        Self {
            network,
            sender_id,
            own_id,
            asked: None,
            instead: Default::default(),
            sending,
            over: Arc::default(),
            tx,
            steps,
            offers: Vec::new(),
            working: false,
            done: false,
            optional: false,
            trying: None,
        }
    }

    fn spawn(&mut self, work: impl FnOnce(Work) + Send + 'static) {
        let w = Work {
            network: self.network.clone(),
            // Who may come is known only for a sending device. The password keeps others out.
            expected: (!self.sending).then(|| self.sender_id.clone()),
            own_id: self.own_id.clone(),
            over: self.over.clone(),
            tx: self.tx.clone(),
        };
        self.working = true;
        let spawned = thread::Builder::new().name("quickshare-network".into()).spawn(move || {
            let (network, over) = (w.network.clone(), w.over.clone());
            work(w);
            // The connection may have ended, and closed the network, before this one was made.
            if over.load(Ordering::SeqCst) {
                network.close();
            }
        });
        if spawned.is_err() {
            let _ = self.tx.send(Step::Failed);
        }
    }

    pub fn patience(&self) -> Duration {
        if self.optional { SHORT_PATIENCE } else { PATIENCE }
    }

    /// The other device offered a network.
    pub fn offered(&mut self, path: UpgradePath) {
        if (self.sending || self.asked.is_some()) && !self.working && !self.done {
            self.trying = Some(path.clone());
            self.spawn(move |w| w.join(&path));
        }
    }

    /// Receiving: the request to the sending device, if that should make the network.
    pub fn ask(&mut self, mediums: &[i32], direct_types: &[i32], role: &MediumRole) -> Option<UpgradePath> {
        let can = |m: i32, role: Option<bool>| mediums.contains(&m) && role == Some(true);
        let mut wanted = Vec::new();
        if can(medium::WIFI_DIRECT, role.direct_owner) {
            wanted.push(medium::WIFI_DIRECT);
        }
        if can(medium::WIFI_HOTSPOT, role.hotspot_host) {
            wanted.push(medium::WIFI_HOTSPOT);
        }
        let first = wanted.first().copied().filter(|_| self.network.prefers_joining())?;
        self.asked = Some(Instant::now());
        self.instead = (mediums.to_vec(), direct_types.to_vec());
        Some(UpgradePath {
            medium: Some(first),
            request: Some(PathRequest { mediums: wanted, metadata: Some(metadata(&*self.network)) }),
            ..Default::default()
        })
    }

    /// Receiving: the sending device makes no network, so this one does.
    pub fn offer_instead(&mut self) {
        if self.asked.take().is_some() {
            let (mediums, direct_types) = std::mem::take(&mut self.instead);
            self.offer(&mediums, &direct_types);
        }
    }

    /// Sending: makes the network that the receiving device asked for. False if it can't.
    pub fn asked_for(&mut self, medium: Option<i32>, request: PathRequest) -> bool {
        let can = self.sending && !self.working && !self.done && !self.network.prefers_joining();
        if can {
            // If it comes to nothing, the other device is told, and makes one itself.
            self.trying = Some(UpgradePath { medium, ..Default::default() });
            self.offer(&request.mediums, &request.metadata.unwrap_or_default().direct_types);
        }
        can
    }

    /// Makes a network for the other device, which can join these.
    pub fn offer(&mut self, mediums: &[i32], direct_types: &[i32]) {
        let direct = mediums.contains(&medium::WIFI_DIRECT)
            && (direct_types.is_empty() || direct_types.contains(&DIRECT_WITH_PASSWORD));
        let hotspot = mediums.contains(&medium::WIFI_HOTSPOT);
        if direct || hotspot {
            self.spawn(move |w| w.host(direct, hotspot));
        } else {
            let _ = self.tx.send(Step::Failed);
        }
    }
}

/// What this device can do on Wi-Fi.
pub(crate) fn metadata(network: &dyn Network) -> MediumMetadata {
    let hosts = Some(!network.prefers_joining());
    let list = network.channels();
    let fast = list.is_empty() || list.iter().any(|c| *c > 5000);
    let channels = (!list.is_empty()).then_some(Channels { channels: list });
    MediumMetadata {
        supports_5_ghz: Some(fast),
        channels: channels.clone(),
        direct_channels: channels.clone(),
        hotspot_channels: channels,
        role: Some(MediumRole {
            direct_owner: hosts,
            direct_client: Some(true),
            hotspot_host: hosts,
            hotspot_client: Some(true),
        }),
        direct_types: vec![DIRECT_WITH_PASSWORD],
    }
}

struct Work {
    network: Arc<dyn Network>,
    own_id: String,
    expected: Option<String>,
    over: Arc<AtomicBool>,
    tx: Sender<Step>,
}

impl Work {
    fn join(self, path: &UpgradePath) {
        let crypto = if path.unencrypted == Some(true) { Crypto::LeftToNetwork } else { Crypto::Kept };
        let link = self.reach(path).and_then(|s| {
            let mut link = Link::tcp(s).ok()?;
            let hello = upgrade_frame(upgrade::CLIENT_INTRODUCTION, |u| {
                u.introduction = Some(ClientIntroduction {
                    endpoint_id: Some(self.own_id.clone()),
                    unencrypted: Some(crypto == Crypto::LeftToNetwork),
                });
            });
            write_frame(&mut link.write, &hello.encode_to_vec()).ok()?;
            if path.supports_ack == Some(true) {
                let ack = read_frame(&mut *link.read, MAX_PLAIN_FRAME, Instant::now() + HELLO).ok()?;
                let ack = OfflineFrame::decode(ack).ok()?.upgrade()?;
                (ack.event == Some(upgrade::CLIENT_INTRODUCTION_ACK)).then_some(())?;
            }
            Some(link)
        });
        let _ = self.tx.send(link.map_or(Step::Failed, |l| Step::Ready(l, crypto)));
    }

    fn reach(&self, path: &UpgradePath) -> Option<TcpStream> {
        let network = |ssid: &Option<String>, password: &Option<String>, frequency, gateway: &Option<String>| {
            Some(WifiNetwork {
                direct: path.medium == Some(medium::WIFI_DIRECT),
                ssid: ssid.clone()?,
                password: password.clone()?,
                frequency: Option::<i32>::unwrap_or_default(frequency).max(0),
                gateway: gateway.as_ref()?.parse().ok()?,
            })
        };
        match path.medium? {
            medium::WIFI_DIRECT => {
                let c = path.direct.as_ref()?;
                let port = u16::try_from(c.port?).ok()?;
                self.network.join(&network(&c.ssid, &c.password, c.frequency, &c.gateway)?, port)
            }
            medium::WIFI_HOTSPOT => {
                let c = path.hotspot.as_ref()?;
                let last = c.addresses.iter().rev().find_map(|a| a.socket().filter(SocketAddr::is_ipv4));
                let port = c.port.and_then(|p| u16::try_from(p).ok()).or(last.map(|a| a.port()))?;
                let gateway = last.map(|a| a.ip().to_string()).or(c.gateway.clone());
                self.network.join(&network(&c.ssid, &c.password, c.frequency, &gateway)?, port)
            }
            _ => None,
        }
    }

    fn host(self, direct: bool, hotspot: bool) {
        #[cfg(not(test))]
        let crypto = Crypto::Kept;
        #[cfg(test)]
        let crypto = if self.network.leaves_crypto_to_network() { Crypto::LeftToNetwork } else { Crypto::Kept };
        let unencrypted = Some(crypto == Crypto::LeftToNetwork);
        let link = (|| {
            let net = self.network.create()?;
            let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
            listener.set_nonblocking(true).ok()?;
            let port = Some(i32::from(listener.local_addr().ok()?.port()));
            let (ssid, password) = (Some(net.ssid), Some(net.password));
            let gateway = Some(net.gateway.to_string());
            let frequency = Some(net.frequency).filter(|f| *f > 0);
            let mut offers = Vec::new();
            // The same network either way: a Wi-Fi Direct group also takes ordinary Wi-Fi devices.
            if hotspot {
                offers.push(UpgradePath {
                    medium: Some(medium::WIFI_HOTSPOT),
                    unencrypted,
                    supports_ack: Some(true),
                    hotspot: Some(WifiHotspot {
                        ssid: ssid.clone(),
                        password: password.clone(),
                        port,
                        gateway: gateway.clone(),
                        frequency,
                        addresses: Vec::new(),
                    }),
                    ..Default::default()
                });
            }
            if direct {
                offers.push(UpgradePath {
                    medium: Some(medium::WIFI_DIRECT),
                    unencrypted,
                    supports_ack: Some(true),
                    direct: Some(WifiDirect { ssid, password, port, frequency, gateway }),
                    ..Default::default()
                });
            }
            self.tx.send(Step::Offer(offers)).ok()?;
            let until = Instant::now() + PATIENCE;
            while Instant::now() < until && !self.over.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((s, _)) => {
                        if let Some(link) = self.greet(s) {
                            return Some(link);
                        }
                    }
                    Err(_) => thread::sleep(Duration::from_millis(50)),
                }
            }
            None
        })();
        let _ = self.tx.send(link.map_or(Step::Failed, |l| Step::Ready(l, crypto)));
    }

    /// Makes sure it's the device we are connected to. Its messages prove that later; this only
    /// keeps strangers on the same network from getting in the way.
    fn greet(&self, s: TcpStream) -> Option<Link> {
        let mut link = Link::tcp(s).ok()?;
        let hello = read_frame(&mut *link.read, MAX_PLAIN_FRAME, Instant::now() + HELLO).ok()?;
        let hello = OfflineFrame::decode(hello).ok()?.upgrade()?;
        let from = hello.introduction.and_then(|i| i.endpoint_id)?;
        if hello.event != Some(upgrade::CLIENT_INTRODUCTION) || self.expected.as_ref().is_some_and(|e| *e != from) {
            return None;
        }
        let ack = upgrade_frame(upgrade::CLIENT_INTRODUCTION_ACK, |u| u.ack = Some(Empty {}));
        write_frame(&mut link.write, &ack.encode_to_vec()).ok()?;
        Some(link)
    }
}

impl ServiceAddress {
    fn socket(&self) -> Option<SocketAddr> {
        let ip = self.ip.as_deref()?;
        let ip = <[u8; 4]>::try_from(ip)
            .map(|b| IpAddr::from(Ipv4Addr::from(b)))
            .or_else(|_| <[u8; 16]>::try_from(ip).map(|b| IpAddr::from(Ipv6Addr::from(b))))
            .ok()?;
        Some(SocketAddr::new(ip, u16::try_from(self.port?).ok().filter(|p| *p != 0)?))
    }
}

pub(crate) fn upgrade_frame(event: i32, fill: impl FnOnce(&mut Upgrade)) -> OfflineFrame {
    OfflineFrame::with(frame::UPGRADE, |v| {
        let mut u = Upgrade { event: Some(event), ..Default::default() };
        fill(&mut u);
        v.upgrade = Some(u);
    })
}
