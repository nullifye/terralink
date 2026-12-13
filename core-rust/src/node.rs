//! The TerraLink node: owns the single-threaded Tokio runtime and wires discovery,
//! mesh routing, Noise sessions, the outbox, call signalling and the voice pipeline.
//!
//! Threading rules:
//! * Every public method returns immediately; network work is spawned onto the runtime.
//! * No internal lock is held while a `NodeEventHandler` callback runs, so platform
//!   code may call back into the core from inside a callback.

use crate::{
    antispam::{AntiSpamGuard, Verdict},
    audio::{AudioPipeline, VoiceEncoder, BLE_BITRATE, BLE_SLOW_BITRATE, FRAME_SAMPLES, MAX_OPUS_BYTES, OPUS_BITRATE},
    crypto::{
        broadcast_signing_input, random_bytes, verify_broadcast, CryptoEngine, DecryptError, HsStep,
        Identity, VoiceCipher, TAG_LEN,
    },
    discovery::{self, now_epoch},
    lora::{self, Priority, RadioEvent},
    mesh::{
        clean_meta, clean_name, valid_peer_id, BatchedChat, Body, BroadcastMsg, CallSignal, DeviceMeta, DirectLink, DirectUpdate,
        Envelope, Hello, PeerStatus, RoutingTable, SecurePayload, SeenCache, Wire, DEFAULT_TTL, MAX_NAME_CHARS,
    },
    storage::{MessageStore, OutboxItem},
    telemetry::safety_number,
    transport::{self, LinkEvent, LinkManager, LinkTarget, MAX_BLE_LINKS},
    CallMode, CallOutcome, CallRecord, CallState, CallStats, ChatMessage, DeliveryStatus, LocalIdentity,
    LinkDelegate, LinkKind, NodeConfig, NodeDiagnostics, NodeEventHandler, PeerDetails, PeerDiagnostics, PeerInfo, PinnedSite, RadioDelegate, RadioStatus,
    SavedPeerRecord, SoundMode, TerraLinkError,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    net::{IpAddr, SocketAddr},
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Arc, Mutex, OnceLock, RwLock,
    },
    thread::{JoinHandle, ThreadId},
    time::{Duration, Instant},
};
use tokio::{
    io::BufReader,
    net::{TcpListener, TcpStream, UdpSocket},
    runtime::{Builder, Handle},
    sync::{broadcast, mpsc, oneshot, watch, Notify},
    time::{interval, sleep, timeout, timeout_at, MissedTickBehavior},
};
use uuid::Uuid;

const SESSION_TIMEOUT: Duration = Duration::from_secs(8);
/// Handshakes across LoRa wait for several packets of airtime each way.
const SLOW_SESSION_TIMEOUT: Duration = Duration::from_secs(60);
/// Outbox retries across LoRa: no sooner than this, so retries don't crowd the air.
const SLOW_BACKOFF_SECS: u64 = 90;
const LORA_HELLO_EVERY: Duration = Duration::from_secs(300);
/// A new name goes out over LoRa at most this often.
const LORA_RENAME_GAP: Duration = Duration::from_secs(60);
const LORA_ANNOUNCE_EVERY: Duration = Duration::from_secs(180);
/// After the set of peers behind us changes, wait this long (for more changes) before announcing.
const LORA_ANNOUNCE_SETTLE: Duration = Duration::from_secs(30);
const LORA_FIRST_ANNOUNCE: Duration = Duration::from_secs(10);
/// Hello requests and hello replies, per LoRa node.
const LORA_ASK_GAP: Duration = Duration::from_secs(60);
const LORA_PACE: Duration = Duration::from_millis(250);
const LORA_TIMERS: Duration = Duration::from_secs(1);
/// How often a pinned site that isn't answering is dialled again.
const PIN_REDIAL: Duration = Duration::from_secs(15);
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const CONN_IDLE: Duration = Duration::from_secs(180);
const RING_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_TEXT_BYTES: usize = 4000;
/// Direct messages across LoRa must stay this short (encrypted text doesn't compress).
const MAX_LORA_TEXT_BYTES: usize = 1000;
const MAX_ATTEMPTS: u32 = 12;
/// Queued messages to one peer travel together, up to this many…
const MAX_BATCH: usize = 16;
/// …and this much text, well under the 64 KB Noise message and frame limits.
const MAX_BATCH_BYTES: usize = 24 * 1024;
const MESSAGE_EXPIRY_SECS: u64 = 24 * 3600;
const VOICE_HEADER: usize = 12;
/// A connected call whose peer no device path reaches (no IP, no Bluetooth link) ends after this.
const CALL_PATH_GRACE: Duration = Duration::from_secs(10);
/// How often the voice sender looks up how the peer is reached (in 20 ms ticks: 200 ms).
const PATH_CHECK_TICKS: u32 = 10;
/// After the platform's voice queue overflowed, a Bluetooth call stays in slow mode this long.
const SLOW_HOLD: Duration = Duration::from_secs(10);
/// Voice packets accepted from one `Wire::Voice` frame.
const MAX_VOICE_PER_FRAME: usize = 4;
/// Battery level below which peers are told immediately (instead of at the next beacon).
const LOW_BATTERY: u8 = 15;
/// Delivery receipts older than this no longer produce latency samples.
const RTT_SAMPLE_MAX: Duration = Duration::from_secs(30);
const MAX_PENDING_RTT: usize = 256;
/// How often a still-present peer's `last_seen` is written to the known-peers table.
const KNOWN_REFRESH: Duration = Duration::from_secs(60);
/// After its TCP port refused us, a neighbour's beacons are ignored this long, so a device whose
/// app stopped listening doesn't flicker back into the list with every beacon.
const REFUSED_HOLD: Duration = Duration::from_secs(30);
/// Neighbour addresses whose connection outcomes are counted for diagnostics.
const MAX_LINK_STATS: usize = 256;
/// Lost peers remembered for diagnostics.
const MAX_DEPARTED: usize = 32;

/// How our TCP connections to one neighbour address fared.
#[derive(Default, Clone, Copy)]
struct LinkStats {
    restarts: u32,
    failures: u32,
    refused: u32,
    last: Option<Instant>,
}

/// Why a peer was lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gone {
    Quiet,
    Goodbye,
    Refused,
    BluetoothClosed,
    RadioDetached,
    LoraReplaced,
}

impl Gone {
    fn describe(self) -> &'static str {
        match self {
            Gone::Quiet => "stopped being heard",
            Gone::Goodbye => "said goodbye (its app stopped)",
            Gone::Refused => "refused connections (its app stopped)",
            Gone::BluetoothClosed => "its Bluetooth link closed",
            Gone::RadioDetached => "the LoRa radio was disconnected",
            Gone::LoraReplaced => "its LoRa node number went to another device",
        }
    }
}

struct Departed {
    id: String,
    name: String,
    why: Gone,
    at: Instant,
}
/// How long `stop` waits for goodbyes to go out.
const BYE_FLUSH: Duration = Duration::from_millis(250);
const SETTING_TRUSTED_ONLY: &str = "trusted_only";
/// "0" when this device doesn't send read receipts (on by default).
const SETTING_READ_RECEIPTS: &str = "read_receipts";
/// Read receipts per message.
const MAX_RECEIPTS: u32 = 64;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    RingingOut,
    RingingIn,
    Connected,
}

/// Why a call ended; together with the call's phase this decides the history entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EndCause {
    /// This user hung up, cancelled or declined.
    Local,
    /// The peer hung up, cancelled or declined.
    Remote,
    /// Nobody answered within RING_TIMEOUT.
    Timeout,
    /// The peer dropped off the network.
    Lost,
    /// The call could not be set up.
    Failed,
}

struct CallSession {
    peer_id: String,
    /// True when this device placed the call.
    outgoing: bool,
    mode: CallMode,
    phase: Phase,
    session_id: u32,
    /// Voice over UDP is accepted from this address (the peer's last IP).
    peer_ip: Option<IpAddr>,
    /// How voice reaches the peer now (kept by the sender).
    path: Option<VoicePath>,
    /// "Wi-Fi", "Bluetooth" or "Bluetooth Long Range", for the call statistics.
    transport: &'static str,
    cipher: Option<Arc<VoiceCipher>>,
    created: Instant,
    connected_at: Option<Instant>,
    tx_task: Option<tokio::task::JoinHandle<()>>,
    /// Outgoing calls: the callee's device is known to be ringing.
    remote_ringing: bool,
}

/// How a call's voice reaches the peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VoicePath {
    /// UDP to the peer's address, while IP reaches it.
    Udp(SocketAddr),
    /// `Wire::Voice` frames on the Bluetooth link to the peer.
    Ble(u32),
}

/// Where a voice packet came from.
enum VoiceFrom<'a> {
    Udp(IpAddr),
    /// The Bluetooth link of this peer.
    Link(&'a str),
}

pub struct Inner {
    pub(crate) id: String,
    name: RwLock<String>,
    pub(crate) port: u16,
    crypto: CryptoEngine,
    store: MessageStore,
    routes: Mutex<RoutingTable>,
    seen: Mutex<SeenCache>,
    links: LinkManager,
    handler: Arc<dyn NodeEventHandler>,
    rt: Handle,
    interval_tx: watch::Sender<u32>,
    outbox_kick: Notify,
    burst: Mutex<crate::discovery::BeaconBurst>,
    /// Sends the next UDP beacon now.
    pub(crate) beacon_kick: Notify,
    session_events: broadcast::Sender<String>,
    call: Mutex<Option<CallSession>>,
    audio: Arc<AudioPipeline>,
    udp: OnceLock<Arc<UdpSocket>>,
    ptt_tx: AtomicBool,
    muted: AtomicBool,
    stopped: AtomicBool,
    meta: DeviceMeta,
    battery: AtomicU8,
    charging: AtomicBool,
    sound: AtomicU8,
    volume: AtomicU8,
    network_mode: RwLock<String>,
    /// message_id → (recipient, last transmit) for latency sampling from delivery receipts.
    pending_rtt: Mutex<HashMap<String, (String, Instant)>>,
    /// Peers whose identity key is already persisted (avoids a DB write per broadcast).
    known_keys: Mutex<HashSet<String>>,
    guard: AntiSpamGuard,
    /// Tell senders when their direct messages are read.
    read_receipts: AtomicBool,
    /// Monotonic origin for the anti-spam clock.
    clock: Instant,
    /// Last known-peers write per present peer: (when, name, ip, port). Bounds DB writes.
    known_written: Mutex<HashMap<String, (Instant, String, String, u16)>>,
    /// Battery, charging, sound and volume last written to `known_peers`, per peer.
    known_status: Mutex<HashMap<String, (u8, bool, u8, u8)>>,
    /// Neighbour addresses whose TCP port refused a connection, and when.
    refused_at: Mutex<HashMap<SocketAddr, Instant>>,
    /// Outcomes of our TCP connections, per neighbour address.
    link_stats: Mutex<HashMap<SocketAddr, LinkStats>>,
    /// Bluetooth links that closed, per peer.
    ble_drops: Mutex<HashMap<String, u32>>,
    /// Recently lost peers and why, oldest first.
    departed: Mutex<VecDeque<Departed>>,
    /// How each peer was last shown as reached, to notice when a new path takes over.
    shown_routes: Mutex<HashMap<String, (LinkKind, u8)>>,
    radio_tx: mpsc::UnboundedSender<(u32, RadioInput)>,
    lora: Mutex<LoraState>,
    pinned: Mutex<Vec<Pin>>,
}

/// Input from the platform's radio driver, handled in order on the runtime.
enum RadioInput {
    Attached(String),
    Data(Vec<u8>),
    Detached,
}

/// LoRa housekeeping per radio.
#[derive(Default)]
struct LoraRadio {
    hello_at: Option<Instant>,
    hello_name: String,
    announce_at: Option<Instant>,
    announce_due: Option<Instant>,
    /// (id, hops, slow) of the last segment announce.
    announced: Vec<(String, u8, bool)>,
}

#[derive(Default)]
struct LoraState {
    radios: HashMap<u32, LoraRadio>,
    /// (radio, node) → when we last asked it for its hello.
    asked: HashMap<(u32, u32), Instant>,
    /// (radio, node) → when we last sent it ours.
    answered: HashMap<(u32, u32), Instant>,
    timers_at: Option<Instant>,
}

struct Pin {
    addr: SocketAddr,
    label: String,
    dialed: Option<Instant>,
}

struct Control {
    shutdown: oneshot::Sender<()>,
    thread: JoinHandle<()>,
    thread_id: ThreadId,
}

pub struct Node {
    inner: Arc<Inner>,
    control: Mutex<Option<Control>>,
}

fn bind_service_sockets(port: u16) -> Result<(std::net::TcpListener, std::net::UdpSocket), TerraLinkError> {
    let candidates: &[u16] = if port == 0 { &[0, 0, 0] } else { &[port, 0, 0] };
    for &p in candidates {
        let Ok(tcp) = std::net::TcpListener::bind(("0.0.0.0", p)) else { continue };
        let Ok(actual) = tcp.local_addr().map(|a| a.port()) else { continue };
        let Ok(udp) = std::net::UdpSocket::bind(("0.0.0.0", actual)) else { continue };
        if tcp.set_nonblocking(true).is_ok() && udp.set_nonblocking(true).is_ok() {
            return Ok((tcp, udp));
        }
    }
    Err(TerraLinkError::NetworkFailure)
}

impl Node {
    pub fn start(config: NodeConfig, handler: Arc<dyn NodeEventHandler>) -> Result<Self, TerraLinkError> {
        let name = clean_name(&config.display_name);
        if config.storage_dir.trim().is_empty() {
            return Err(TerraLinkError::InvalidInput);
        }
        fs::create_dir_all(&config.storage_dir).map_err(|_| TerraLinkError::StorageFailure)?;
        let identity = Identity::load_or_create(&config.storage_dir)?;
        let store = MessageStore::open(&config.storage_dir)?;
        let (tcp, udp) = bind_service_sockets(config.listen_port)?;
        let port = tcp.local_addr().map_err(|_| TerraLinkError::NetworkFailure)?.port();

        let rt = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| TerraLinkError::NetworkFailure)?;
        let id = identity.peer_id.clone();
        let meta = DeviceMeta {
            brand: config.device_brand.clone(),
            model: config.device_model.clone(),
            os: config.os_version.clone(),
            app: config.app_version.clone(),
        }
        .sanitized();
        let hello = transport::encode_wire(&Wire::Hello(Hello {
            peer_id: id.clone(),
            name: name.clone(),
            port,
            meta: meta.clone(),
            status: PeerStatus {
                beacon_secs: config.beacon_interval_secs.clamp(2, 300),
                ..PeerStatus::default()
            },
        }))
        .ok_or(TerraLinkError::NetworkFailure)?;
        let (blocked, trusted) = store.load_blocked_and_trusted_sets();
        let trusted_only = store.get_setting(SETTING_TRUSTED_ONLY).as_deref() == Some("1");
        let read_receipts = store.get_setting(SETTING_READ_RECEIPTS).as_deref() != Some("0");
        let guard = AntiSpamGuard::new(blocked, trusted, trusted_only);
        let (interval_tx, _) = watch::channel(config.beacon_interval_secs.clamp(2, 300));
        let (session_events, _) = broadcast::channel(64);
        let (radio_tx, radio_rx) = mpsc::unbounded_channel();
        let pinned: Vec<Pin> = store
            .pinned_sites()
            .into_iter()
            .filter_map(|(a, port, label)| {
                let ip: IpAddr = a.parse().ok()?;
                Some(Pin { addr: SocketAddr::new(ip, port), label, dialed: None })
            })
            .collect();

        let inner = Arc::new(Inner {
            routes: Mutex::new(RoutingTable::new(&id)),
            id,
            name: RwLock::new(name),
            port,
            crypto: CryptoEngine::new(identity),
            store,
            seen: Mutex::new(SeenCache::default()),
            links: LinkManager::new(rt.handle().clone(), hello),
            handler,
            rt: rt.handle().clone(),
            interval_tx,
            outbox_kick: Notify::new(),
            burst: Mutex::new({
                // Starting up counts as a network change.
                let mut b = crate::discovery::BeaconBurst::default();
                b.start(Instant::now());
                b
            }),
            beacon_kick: Notify::new(),
            session_events,
            call: Mutex::new(None),
            audio: Arc::new(AudioPipeline::new()),
            udp: OnceLock::new(),
            ptt_tx: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            meta,
            battery: AtomicU8::new(255),
            charging: AtomicBool::new(false),
            sound: AtomicU8::new(0),
            volume: AtomicU8::new(255),
            network_mode: RwLock::new(String::new()),
            pending_rtt: Mutex::new(HashMap::new()),
            known_keys: Mutex::new(HashSet::new()),
            guard,
            read_receipts: AtomicBool::new(read_receipts),
            clock: Instant::now(),
            known_written: Mutex::new(HashMap::new()),
            known_status: Mutex::new(HashMap::new()),
            refused_at: Mutex::new(HashMap::new()),
            link_stats: Mutex::new(HashMap::new()),
            ble_drops: Mutex::new(HashMap::new()),
            departed: Mutex::new(VecDeque::new()),
            shown_routes: Mutex::new(HashMap::new()),
            radio_tx,
            lora: Mutex::new(LoraState::default()),
            pinned: Mutex::new(pinned),
        });

        let weak = Arc::downgrade(&inner);
        inner.links.set_on_event(Arc::new(move |addr, event| {
            if let Some(i) = weak.upgrade() {
                i.on_link_event(addr, event);
            }
        }));

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let task_inner = inner.clone();
        let enable_discovery = config.enable_discovery;
        let thread = std::thread::Builder::new()
            .name("terralink-core".into())
            .spawn(move || {
                rt.block_on(async move {
                    match (TcpListener::from_std(tcp), UdpSocket::from_std(udp)) {
                        (Ok(listener), Ok(udp)) => {
                            let udp = Arc::new(udp);
                            let _ = task_inner.udp.set(udp.clone());
                            tokio::spawn(listener_loop(task_inner.clone(), listener));
                            tokio::spawn(voice_rx_loop(task_inner.clone(), udp));
                            if enable_discovery {
                                tokio::spawn(discovery::run(task_inner.clone()));
                            }
                            tokio::spawn(maintenance_loop(task_inner.clone()));
                            tokio::spawn(radio_loop(task_inner.clone(), radio_rx));
                        }
                        _ => eprintln!("[terralink] failed to register sockets with the runtime"),
                    }
                    let _ = shutdown_rx.await;
                });
                // Dropping the runtime cancels every task and closes all sockets.
            })
            .map_err(|_| TerraLinkError::NetworkFailure)?;
        let thread_id = thread.thread().id();

        Ok(Self {
            inner,
            control: Mutex::new(Some(Control {
                shutdown: shutdown_tx,
                thread,
                thread_id,
            })),
        })
    }

    pub fn stop(&self) {
        let ctl = self.control.lock().ok().and_then(|mut c| c.take());
        let Some(ctl) = ctl else { return };
        let had_call = self.inner.call.lock().map(|c| c.is_some()).unwrap_or(false);
        self.inner.end_call(); // notifies the remote side while the runtime is still up
        let said_bye = self.inner.say_goodbye();
        self.inner.stopped.store(true, Ordering::SeqCst);
        if (had_call || said_bye) && std::thread::current().id() != ctl.thread_id {
            std::thread::sleep(BYE_FLUSH); // let CALL_END and goodbyes flush
        }
        self.inner.audio.deactivate();
        self.inner.links.close_all();
        let _ = ctl.shutdown.send(());
        // Never join from the runtime thread itself (e.g. stop called from a callback).
        if std::thread::current().id() != ctl.thread_id {
            let _ = ctl.thread.join();
        }
    }

    pub fn audio(&self) -> Arc<AudioPipeline> {
        self.inner.audio.clone()
    }

    pub fn identity(&self) -> LocalIdentity {
        LocalIdentity {
            peer_id: self.inner.id.clone(),
            display_name: self.inner.name(),
            listen_port: self.inner.port,
        }
    }

    pub fn peer_id(&self) -> &str {
        &self.inner.id
    }

    pub fn port(&self) -> u16 {
        self.inner.port
    }

    pub fn set_beacon_interval(&self, secs: u32) {
        let _ = self.inner.interval_tx.send(secs.clamp(2, 300));
        self.inner.refresh_hello();
    }

    /// BLE sighting from the platform scanner. Cheap; emits `on_peer_upserted` only when the
    /// smoothed reading moved enough to matter.
    pub fn update_peer_rssi(&self, peer_ref: &str, rssi_dbm: i16) {
        let info = match self.inner.routes.lock() {
            Ok(mut r) => r.update_rssi(peer_ref, rssi_dbm, Instant::now()),
            Err(_) => return,
        };
        if let Some(info) = info {
            self.inner.emit_peer(info);
        }
    }

    /// Battery level (0–100, 255 = none). Peers learn about it with the next beacon/announce;
    /// charging toggles and dropping under 15 % are pushed immediately.
    pub fn set_battery_status(&self, percent: u8, charging: bool) {
        let inner = &self.inner;
        let percent = if percent <= 100 { percent } else { 255 };
        let charging = charging && percent <= 100;
        let old = inner.battery.swap(percent, Ordering::Relaxed);
        let was_charging = inner.charging.swap(charging, Ordering::Relaxed);
        let first = old == 255 && percent != 255;
        let went_low = percent < LOW_BATTERY && (old >= LOW_BATTERY || old == 255);
        if first || went_low || charging != was_charging {
            inner.push_status();
        }
    }

    /// Alert mode and volume. Mode changes and muting/unmuting are pushed immediately (they decide
    /// whether a call will be heard); other volume steps ride the next beacon.
    pub fn set_sound_status(&self, mode: SoundMode, volume_percent: u8) {
        let inner = &self.inner;
        let volume = if volume_percent <= 100 { volume_percent } else { 255 };
        let old_mode = inner.sound.swap(mode.to_wire(), Ordering::Relaxed);
        let old_vol = inner.volume.swap(volume, Ordering::Relaxed);
        if old_mode != mode.to_wire() || (old_vol == 0) != (volume == 0) {
            inner.push_status();
        }
    }

    pub fn set_network_mode(&self, mode: &str) {
        let mode = clean_meta(mode);
        let changed = match self.inner.network_mode.write() {
            Ok(mut m) if *m != mode => {
                *m = mode;
                true
            }
            _ => false,
        };
        if changed {
            self.inner.push_status();
        }
        // The platforms call this whenever the network mode or address changes.
        self.inner.start_burst();
        // Neighbours on a network this device left go over Bluetooth or LoRa now, instead of
        // waiting for their IP to go quiet.
        let nets = crate::discovery::local_ipv4_nets();
        let moved = self.inner.routes.lock().map(|mut r| r.ip_unroutable(&nets, Instant::now())).unwrap_or_default();
        for info in moved {
            self.inner.emit_peer(info);
        }
    }

    /// The diagnostics screen: every peer's route, recent losses, and link trouble.
    pub fn diagnostics(&self) -> NodeDiagnostics {
        self.inner.diagnostics()
    }

    /// Everything the peer info screen needs beyond `PeerInfo`. Works for offline peers too.
    pub fn peer_details(&self, peer_id: &str) -> Option<PeerDetails> {
        let inner = &self.inner;
        if !valid_peer_id(peer_id) || peer_id == inner.id {
            return None;
        }
        let key = inner.store.peer_key(peer_id);
        let known = inner.store.known_peer(peer_id);
        let rtt_ms = inner.routes.lock().ok().and_then(|r| r.rtt_ms(peer_id));
        let stats = inner.store.peer_stats(peer_id);
        Some(PeerDetails {
            peer_id: peer_id.to_string(),
            safety_number: key.map(|(k, _)| safety_number(&inner.crypto.identity.ed_public, &k)),
            verified: key.map(|(_, v)| v).unwrap_or(false),
            rtt_ms: rtt_ms.map(|v| (v * 10.0).round() / 10.0),
            first_contact_epoch: stats.first_contact,
            messages_sent: stats.sent,
            messages_received: stats.received,
            calls: stats.calls,
            trusted: inner.guard.is_trusted(peer_id),
            blocked: inner.guard.is_blocked(peer_id),
            connection_count: known.as_ref().map(|k| k.connection_count).unwrap_or(0),
            known_since_epoch: known.map(|k| k.first_seen_epoch).filter(|&e| e > 0),
        })
    }

    pub fn set_peer_verified(&self, peer_id: &str, verified: bool) -> Result<(), TerraLinkError> {
        if !valid_peer_id(peer_id) {
            return Err(TerraLinkError::InvalidInput);
        }
        if self.inner.store.set_peer_verified(peer_id, verified) {
            Ok(())
        } else {
            Err(TerraLinkError::PeerNotFound)
        }
    }

    /// Renames this node at runtime: new beacons, hellos, broadcasts and messages carry the new
    /// name, and direct neighbours are told immediately so their peer lists update.
    pub fn set_display_name(&self, name: &str) -> Result<(), TerraLinkError> {
        let clean: String = name.chars().filter(|c| !c.is_control()).take(MAX_NAME_CHARS).collect();
        let clean = clean.trim().to_string();
        if clean.is_empty() {
            return Err(TerraLinkError::InvalidInput);
        }
        let inner = &self.inner;
        if let Ok(mut n) = inner.name.write() {
            *n = clean;
        }
        inner.refresh_hello();
        let neighbors = inner.routes.lock().map(|r| r.neighbors()).unwrap_or_default();
        for (_, link) in neighbors {
            inner.links.send_hello(link);
        }
        // Wakes the discovery loop for an immediate beacon with the new name.
        inner.interval_tx.send_modify(|_| {});
        Ok(())
    }

    pub fn register_external_peer(&self, ip: &str, port: u16) -> Result<(), TerraLinkError> {
        let ip: IpAddr = ip.trim().parse().map_err(|_| TerraLinkError::InvalidInput)?;
        if port == 0 || ip.is_unspecified() || ip.is_multicast() {
            return Err(TerraLinkError::InvalidInput);
        }
        self.inner.links.send_hello(LinkTarget::Tcp(SocketAddr::new(ip, port)));
        Ok(())
    }

    pub fn set_link_delegate(&self, delegate: Arc<dyn LinkDelegate>) {
        self.inner.links.set_delegate(delegate);
    }

    /// The platform opened a Bluetooth link: the core says hello on it and reads from it.
    pub fn link_opened(&self, link_id: u32, outgoing: bool) {
        let inner = &self.inner;
        // A reused id would break the platform's contract; leave the open link alone.
        if inner.is_stopped() || inner.links.ble_outgoing(link_id).is_some() {
            return;
        }
        match inner.links.ble_opened(link_id, outgoing) {
            Some(rx) => {
                inner.rt.spawn(ble_reader(inner.clone(), link_id, rx));
            }
            // Too many links: refuse this one.
            None => inner.links.refuse_ble(link_id),
        }
    }

    pub fn link_data(&self, link_id: u32, data: Vec<u8>) {
        self.inner.links.ble_data(link_id, data);
    }

    pub fn link_closed(&self, link_id: u32) {
        self.inner.links.ble_closed(link_id);
    }

    /// The platform says a Bluetooth link switched to (or from) a slow mode (Long Range).
    pub fn set_link_slow(&self, link_id: u32, slow: bool) {
        self.inner.links.set_ble_slow(link_id, slow);
    }

    /// Whether a Bluetooth link to the device advertising `id_prefix` would help: none is open
    /// to it, IP doesn't reach it, and there is room for another link.
    pub fn link_wanted(&self, id_prefix: &str) -> bool {
        let inner = &self.inner;
        !inner.is_stopped()
            && inner.links.ble_count() < MAX_BLE_LINKS
            && inner.routes.lock().map(|r| r.ble_wanted(id_prefix)).unwrap_or(false)
    }

    pub fn set_radio_delegate(&self, delegate: Arc<dyn RadioDelegate>) {
        self.inner.links.radios.set_delegate(delegate);
    }

    pub fn radio_attached(&self, radio_id: u32, name: &str) {
        let _ = self.inner.radio_tx.send((radio_id, RadioInput::Attached(name.to_string())));
    }

    pub fn radio_data(&self, radio_id: u32, data: Vec<u8>) {
        let _ = self.inner.radio_tx.send((radio_id, RadioInput::Data(data)));
    }

    pub fn radio_detached(&self, radio_id: u32) {
        let _ = self.inner.radio_tx.send((radio_id, RadioInput::Detached));
    }

    pub fn radio_status(&self) -> Vec<RadioStatus> {
        let inner = &self.inner;
        inner
            .links
            .radios
            .status()
            .into_iter()
            .map(|s| RadioStatus {
                lora_peers: inner
                    .routes
                    .lock()
                    .map(|r| r.lora_count(s.radio_id).min(u16::MAX as usize) as u16)
                    .unwrap_or(0),
                radio_id: s.radio_id,
                name: s.name,
                node_num: s.node_num,
                ready: s.ready,
                queued: s.queued,
            })
            .collect()
    }

    /// Saves an address to keep connected (a device across a routed long-range Wi-Fi link) and
    /// dials it now.
    pub fn add_pinned_site(&self, address: &str, port: u16, label: &str) -> Result<(), TerraLinkError> {
        let ip: IpAddr = address.trim().parse().map_err(|_| TerraLinkError::InvalidInput)?;
        if port == 0 || ip.is_unspecified() || ip.is_multicast() {
            return Err(TerraLinkError::InvalidInput);
        }
        let label = clean_meta(label);
        let addr = SocketAddr::new(ip, port);
        self.inner.store.put_pinned_site(&ip.to_string(), port, &label)?;
        if let Ok(mut p) = self.inner.pinned.lock() {
            p.retain(|x| x.addr != addr);
            p.push(Pin { addr, label, dialed: Some(Instant::now()) });
        }
        self.inner.links.send_hello(LinkTarget::Tcp(addr));
        Ok(())
    }

    pub fn remove_pinned_site(&self, address: &str, port: u16) {
        let address = address.trim();
        let key = address.parse::<IpAddr>().map(|ip| ip.to_string()).unwrap_or_else(|_| address.to_string());
        self.inner.store.delete_pinned_site(&key, port);
        if let Ok(mut p) = self.inner.pinned.lock() {
            p.retain(|x| !(x.addr.ip().to_string() == key && x.addr.port() == port));
        }
    }

    pub fn pinned_sites(&self) -> Vec<PinnedSite> {
        let inner = &self.inner;
        let pins: Vec<(SocketAddr, String)> =
            inner.pinned.lock().map(|p| p.iter().map(|x| (x.addr, x.label.clone())).collect()).unwrap_or_default();
        let Ok(r) = inner.routes.lock() else { return Vec::new() };
        pins.into_iter()
            .map(|(addr, label)| {
                let (peer_id, peer_name, connected) = r.ip_neighbor_at(addr).unwrap_or_default();
                PinnedSite {
                    address: addr.ip().to_string(),
                    port: addr.port(),
                    label,
                    peer_id: if connected { peer_id } else { String::new() },
                    peer_name: if connected { peer_name } else { String::new() },
                    connected,
                }
            })
            .collect()
    }

    /// Peers currently reachable, without blocked ones (they stay in the routing table so the mesh
    /// keeps relaying through and for them).
    pub fn list_peers(&self) -> Vec<PeerInfo> {
        let mut v = self.inner.routes.lock().map(|r| r.list()).unwrap_or_default();
        v.retain(|p| !self.inner.guard.is_blocked(&p.peer_id));
        v
    }

    pub fn known_peers(&self) -> Vec<SavedPeerRecord> {
        let mut v = self.inner.store.get_known_peers();
        v.retain(|p| p.peer_id != self.inner.id);
        v
    }

    /// Personal block: drops the peer's traffic to this user, hides it, ends a call with it and
    /// pauses queued messages to it. Its traffic is still relayed for other peers.
    pub fn set_peer_blocked(&self, peer_id: &str, blocked: bool) -> Result<(), TerraLinkError> {
        let inner = &self.inner;
        if !valid_peer_id(peer_id) || peer_id == inner.id {
            return Err(TerraLinkError::InvalidInput);
        }
        inner.store.set_peer_blocked(peer_id, blocked, now_epoch())?;
        inner.guard.set_blocked(peer_id, blocked);
        if blocked {
            let in_call = inner.call.lock().ok().and_then(|c| c.as_ref().map(|s| s.peer_id == peer_id)).unwrap_or(false);
            if in_call {
                inner.end_call();
            }
            inner.crypto.drop_session(peer_id);
            inner.handler.on_peer_lost(peer_id.to_string());
        } else {
            inner.reveal_peer(peer_id);
        }
        Ok(())
    }

    /// Trusted peers skip rate limits and reach this user in trusted-only mode. Trusting also
    /// unblocks the peer and accepts any pending message request.
    pub fn set_peer_trusted(&self, peer_id: &str, trusted: bool) -> Result<(), TerraLinkError> {
        let inner = &self.inner;
        if !valid_peer_id(peer_id) || peer_id == inner.id {
            return Err(TerraLinkError::InvalidInput);
        }
        let was_blocked = inner.guard.is_blocked(peer_id);
        inner.store.set_peer_trusted(peer_id, trusted, now_epoch())?;
        inner.guard.set_trusted(peer_id, trusted);
        if trusted && was_blocked {
            inner.reveal_peer(peer_id);
        }
        Ok(())
    }

    pub fn set_trusted_only_mode(&self, enabled: bool) {
        self.inner.guard.set_trusted_only(enabled);
        self.inner.store.set_setting(SETTING_TRUSTED_ONLY, if enabled { "1" } else { "0" });
    }

    pub fn trusted_only_mode(&self) -> bool {
        self.inner.guard.trusted_only()
    }

    pub fn send_direct_message(&self, peer_id: &str, text: &str) -> Result<String, TerraLinkError> {
        self.inner.send_direct(peer_id, text)
    }

    /// Puts a failed direct message back in the queue: a fresh set of attempts and 24 h.
    pub fn retry_message(&self, message_id: &str) -> Result<(), TerraLinkError> {
        if !self.inner.store.requeue_failed(message_id, now_epoch()) {
            return Err(TerraLinkError::InvalidInput);
        }
        self.inner.handler.on_message_status(message_id.to_string(), DeliveryStatus::Pending);
        self.inner.outbox_kick.notify_one();
        Ok(())
    }

    pub fn send_broadcast_message(&self, text: &str) -> Result<String, TerraLinkError> {
        self.inner.send_broadcast(text)
    }

    pub fn history(&self, peer_id: Option<&str>, limit: u32) -> Vec<ChatMessage> {
        self.inner.store.get_history(peer_id, limit)
    }

    pub fn history_before(&self, peer_id: Option<&str>, before_id: &str, limit: u32) -> Vec<ChatMessage> {
        self.inner.store.get_history_before(peer_id, before_id, limit)
    }

    pub fn history_from(&self, peer_id: Option<&str>, message_id: &str, limit: u32) -> Vec<ChatMessage> {
        self.inner.store.get_history_from(peer_id, message_id, limit)
    }

    pub fn search(&self, peer_id: Option<&str>, query: &str, limit: u32) -> Vec<ChatMessage> {
        self.inner.store.search(peer_id, query, limit)
    }

    pub fn unread_counts(&self) -> Vec<crate::UnreadCount> {
        self.inner.store.unread_counts()
    }

    /// The user saw a conversation: its messages stop counting as unread, and read receipts go
    /// to the sender when they are on.
    pub fn mark_read(&self, peer_id: Option<&str>) {
        let receipts = self.inner.read_receipts.load(Ordering::Relaxed);
        if self.inner.store.mark_seen(peer_id, receipts) && receipts && peer_id.is_some() {
            self.inner.outbox_kick.notify_one();
        }
    }

    pub fn set_read_receipts(&self, enabled: bool) {
        self.inner.read_receipts.store(enabled, Ordering::Relaxed);
        self.inner.store.set_setting(SETTING_READ_RECEIPTS, if enabled { "1" } else { "0" });
        if !enabled {
            self.inner.store.drop_pending_receipts();
        }
    }

    pub fn read_receipts(&self) -> bool {
        self.inner.read_receipts.load(Ordering::Relaxed)
    }

    pub fn start_call(&self, peer_id: &str, mode: CallMode) -> Result<(), TerraLinkError> {
        self.inner.start_call(peer_id, mode)
    }

    pub fn accept_call(&self) -> Result<(), TerraLinkError> {
        self.inner.accept_call()
    }

    pub fn reject_call(&self) {
        self.inner.reject_call()
    }

    pub fn end_call(&self) {
        self.inner.end_call()
    }

    pub fn set_ptt_transmitting(&self, active: bool) {
        self.inner.set_ptt(active)
    }

    pub fn set_mic_muted(&self, muted: bool) {
        self.inner.muted.store(muted, Ordering::Relaxed);
    }

    pub fn call_stats(&self) -> Option<CallStats> {
        self.inner.call_stats()
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Inner {
    pub(crate) fn name(&self) -> String {
        self.name.read().map(|n| n.clone()).unwrap_or_default()
    }

    pub(crate) fn beacon_interval(&self) -> Duration {
        Duration::from_secs(u64::from(*self.interval_tx.borrow()))
    }

    /// Beacons fast for a while (see `BeaconBurst`), starting with one now.
    pub(crate) fn start_burst(&self) {
        if let Ok(mut b) = self.burst.lock() {
            b.start(Instant::now());
        }
        self.beacon_kick.notify_one();
    }

    pub(crate) fn next_beacon_gap(&self) -> Duration {
        let interval = self.beacon_interval();
        self.burst.lock().map(|b| b.gap(interval, Instant::now())).unwrap_or(interval)
    }

    pub(crate) fn interval_watch(&self) -> watch::Receiver<u32> {
        self.interval_tx.subscribe()
    }

    pub(crate) fn device_meta(&self) -> &DeviceMeta {
        &self.meta
    }

    /// This node's current advertised status. Takes the routing lock briefly.
    pub(crate) fn status(&self) -> PeerStatus {
        let (direct, reach) = self.routes.lock().map(|r| r.counts()).unwrap_or((0, 0));
        PeerStatus {
            battery: self.battery.load(Ordering::Relaxed),
            charging: self.charging.load(Ordering::Relaxed),
            beacon_secs: *self.interval_tx.borrow(),
            net: self.network_mode.read().map(|m| m.clone()).unwrap_or_default(),
            direct,
            reach,
            sound: self.sound.load(Ordering::Relaxed),
            volume: self.volume.load(Ordering::Relaxed),
        }
    }

    /// Rebuilds the hello frame sent on every new TCP link.
    fn refresh_hello(&self) {
        let hello = Hello {
            peer_id: self.id.clone(),
            name: self.name(),
            port: self.port,
            meta: self.meta.clone(),
            status: self.status(),
        };
        if let Some(frame) = transport::encode_wire(&Wire::Hello(hello)) {
            self.links.set_hello(frame);
        }
    }

    /// Tells peers about a significant status change now rather than at the next beacon.
    fn push_status(&self) {
        self.refresh_hello();
        self.interval_tx.send_modify(|_| {}); // immediate multicast beacon
        let neighbors: Vec<String> = self
            .routes
            .lock()
            .map(|r| r.neighbors().into_iter().map(|(id, _)| id).collect())
            .unwrap_or_default();
        for n in neighbors {
            self.send_announce_to(&n); // reaches neighbours that only know us over TCP
        }
    }

    fn now_ms(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    /// Single exit for peer updates: records the sighting and hides blocked peers from the UI.
    fn emit_peer(&self, info: PeerInfo) {
        self.record_known(&info);
        self.note_route(&info);
        if !self.guard.is_blocked(&info.peer_id) {
            self.handler.on_peer_upserted(info);
        }
    }

    /// A peer is now reached another way (Wi-Fi gave way to Bluetooth, a relay took over, it
    /// came back after being lost …): messages that went out on the old path and weren't
    /// confirmed go again now, instead of at their next retry.
    fn note_route(&self, info: &PeerInfo) {
        let shown = (info.link_kind, info.hop_count);
        let before = self.shown_routes.lock().ok().and_then(|mut m| m.insert(info.peer_id.clone(), shown));
        // Also sends read receipts that were waiting for this peer.
        if before != Some(shown) {
            self.store.retry_now(&info.peer_id);
            self.outbox_kick.notify_one();
        }
    }

    fn on_link_event(&self, addr: SocketAddr, event: LinkEvent) {
        if let Ok(mut s) = self.link_stats.lock() {
            if s.len() >= MAX_LINK_STATS && !s.contains_key(&addr) {
                s.retain(|_, st| st.last.is_some_and(|t| t.elapsed() < Duration::from_secs(3600)));
                if s.len() >= MAX_LINK_STATS {
                    s.clear();
                }
            }
            let st = s.entry(addr).or_default();
            match event {
                LinkEvent::Refused => st.refused += 1,
                LinkEvent::Unreachable => st.failures += 1,
                LinkEvent::Restarted => st.restarts += 1,
            }
            st.last = Some(Instant::now());
        }
        match event {
            LinkEvent::Refused => self.on_refused(addr),
            LinkEvent::Unreachable => self.on_unreachable(addr),
            LinkEvent::Restarted => {}
        }
    }

    /// A connection to a neighbour failed or timed out: its IP no longer counts as working, so
    /// Bluetooth (a link may open now) or LoRa takes over until IP traffic arrives again.
    fn on_unreachable(&self, addr: SocketAddr) {
        let info = self.routes.lock().ok().and_then(|mut r| r.ip_failed(addr, Instant::now()));
        if let Some(info) = info {
            self.emit_peer(info);
        }
    }

    fn diagnostics(&self) -> NodeDiagnostics {
        let now = Instant::now();
        let routes = self.routes.lock().map(|r| r.diagnostics(now)).unwrap_or_default();
        let queued = self.store.queued_counts();
        let stats = self.link_stats.lock().map(|s| s.clone()).unwrap_or_default();
        let drops = self.ble_drops.lock().map(|d| d.clone()).unwrap_or_default();
        let secs = |d: Duration| d.as_secs().min(u64::from(u32::MAX)) as u32;
        let mut peers: Vec<PeerDiagnostics> = routes
            .into_iter()
            .map(|d| {
                let st = d.addr.and_then(|a| stats.get(&a).copied()).unwrap_or_default();
                PeerDiagnostics {
                    queued_messages: queued.get(&d.id).copied().unwrap_or(0),
                    bluetooth_drops: drops.get(&d.id).copied().unwrap_or(0),
                    peer_id: d.id,
                    display_name: d.name,
                    present: true,
                    route: d.route,
                    heard_secs_ago: secs(d.heard),
                    ip_heard_secs_ago: d.ip_heard.map(secs),
                    lora_heard_secs_ago: d.lora_heard.map(secs),
                    signal_bars: d.bars,
                    rtt_ms: d.rtt_ms,
                    rssi_dbm: d.rssi,
                    link_restarts: st.restarts,
                    connect_failures: st.failures,
                    refused: st.refused,
                    note: String::new(),
                }
            })
            .collect();
        peers.sort_by(|a, b| b.signal_bars.cmp(&a.signal_bars).then_with(|| a.display_name.cmp(&b.display_name)));
        let present: HashSet<String> = peers.iter().map(|p| p.peer_id.clone()).collect();
        if let Ok(d) = self.departed.lock() {
            for g in d.iter().rev().filter(|g| !present.contains(&g.id)) {
                let ago = now.saturating_duration_since(g.at);
                peers.push(PeerDiagnostics {
                    peer_id: g.id.clone(),
                    display_name: g.name.clone(),
                    present: false,
                    route: "gone".into(),
                    heard_secs_ago: secs(ago),
                    ip_heard_secs_ago: None,
                    lora_heard_secs_ago: None,
                    signal_bars: 0,
                    rtt_ms: None,
                    rssi_dbm: crate::telemetry::RSSI_UNKNOWN,
                    queued_messages: queued.get(&g.id).copied().unwrap_or(0),
                    link_restarts: 0,
                    connect_failures: 0,
                    refused: 0,
                    bluetooth_drops: drops.get(&g.id).copied().unwrap_or(0),
                    note: g.why.describe().into(),
                });
            }
        }
        let network_mode = self.network_mode.read().map(|m| m.clone()).unwrap_or_default();
        let beacon_interval_secs = *self.interval_tx.borrow();
        let fast_beacons = self.next_beacon_gap() < self.beacon_interval();
        let bluetooth_links = self.links.ble_count().min(u16::MAX as usize) as u16;
        let report = diagnostics_report(
            &self.name(),
            &self.id,
            &self.meta.app,
            &network_mode,
            beacon_interval_secs,
            fast_beacons,
            bluetooth_links,
            &peers,
        );
        NodeDiagnostics { network_mode, beacon_interval_secs, fast_beacons, bluetooth_links, peers, report }
    }

    /// Writes to `known_peers` only when a peer appears, changes name/address, or once a minute,
    /// and its battery and ring status whenever they change.
    fn record_known(&self, info: &PeerInfo) {
        self.record_known_sighting(info);
        let status = (info.battery_percent, info.battery_charging, info.sound_mode.to_wire(), info.volume_percent);
        if status.0 > 100 && status.2 == 0 {
            return;
        }
        let changed = self
            .known_status
            .lock()
            .map(|mut m| m.insert(info.peer_id.clone(), status) != Some(status))
            .unwrap_or(false);
        if changed {
            self.store.set_known_status(&info.peer_id, status.0, status.1, status.2, status.3);
        }
    }

    fn record_known_sighting(&self, info: &PeerInfo) {
        let Ok(mut w) = self.known_written.lock() else { return };
        let (appeared, due) = match w.get(&info.peer_id) {
            None => (true, true),
            Some((at, name, ip, port)) => (
                false,
                at.elapsed() >= KNOWN_REFRESH
                    || *name != info.display_name
                    || (!info.ip_address.is_empty() && (*ip != info.ip_address || *port != info.port)),
            ),
        };
        if !due {
            return;
        }
        w.insert(
            info.peer_id.clone(),
            (Instant::now(), info.display_name.clone(), info.ip_address.clone(), info.port),
        );
        drop(w);
        self.store.upsert_known_peer(
            &info.peer_id,
            &info.display_name,
            &info.ip_address,
            info.port,
            now_epoch(),
            appeared,
        );
    }

    /// Re-shows an unblocked peer that is still in range.
    fn reveal_peer(&self, peer_id: &str) {
        let info = self.routes.lock().ok().and_then(|r| r.info(peer_id));
        if let Some(info) = info {
            self.handler.on_peer_upserted(info);
        }
        self.outbox_kick.notify_one();
    }

    /// Persists a peer's verified identity key (once per run per peer).
    fn remember_key(&self, peer: &str, ed_pub: &[u8; 32]) {
        let new = self.known_keys.lock().map(|mut k| k.insert(peer.to_string())).unwrap_or(false);
        if new {
            self.store.put_peer_key(peer, ed_pub);
        }
    }

    fn peer_timeout(&self) -> Duration {
        (self.beacon_interval() * 3).max(Duration::from_secs(15))
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    // ---------------------------------------------------------------------
    // Neighbours & routing
    // ---------------------------------------------------------------------

    /// A hello (or beacon) arrived over IP.
    pub(crate) fn on_neighbor_seen(
        self: &Arc<Self>,
        peer_id: String,
        name: String,
        meta: &DeviceMeta,
        status: &PeerStatus,
        ip: IpAddr,
        port: u16,
    ) {
        if peer_id == self.id || !valid_peer_id(&peer_id) || port == 0 {
            return;
        }
        let link = DirectLink::Ip(SocketAddr::new(ip, port));
        let update = match self.routes.lock() {
            Ok(mut r) => r.upsert_link(&peer_id, &name, meta, status, link, Instant::now()),
            Err(_) => return,
        };
        self.apply_direct_update(&peer_id, update);
    }

    /// A hello arrived on Bluetooth link `link`. When two links reach the same peer (both sides
    /// connected at once), both ends keep the one opened by the lower PeerID.
    fn on_ble_hello(self: &Arc<Self>, link: u32, h: Hello) {
        // Bytes still buffered from a link that has since closed.
        let Some(outgoing) = self.links.ble_outgoing(link) else { return };
        let peer = h.peer_id;
        if peer == self.id || !valid_peer_id(&peer) {
            self.links.close_ble(link);
            return;
        }
        let mut use_link = link;
        let mut replaced = None;
        let existing = self.routes.lock().ok().and_then(|r| r.ble_link(&peer));
        if let Some(other) = existing.filter(|o| *o != link) {
            let keep_new = if outgoing { self.id < peer } else { peer < self.id };
            if keep_new {
                replaced = Some(other);
            } else {
                use_link = other;
            }
        }
        let update = match self.routes.lock() {
            Ok(mut r) => r.upsert_link(&peer, &h.name, &h.meta, &h.status, DirectLink::Ble(use_link), Instant::now()),
            Err(_) => return,
        };
        if use_link != link {
            self.links.close_ble(link);
        }
        if let Some(other) = replaced {
            self.links.close_ble(other);
        }
        self.apply_direct_update(&peer, update);
    }

    fn apply_direct_update(self: &Arc<Self>, peer_id: &str, update: DirectUpdate) {
        if let Some(link) = update.close_ble {
            self.links.close_ble(link);
        }
        self.peers_lost(update.lost, Gone::LoraReplaced);
        if let Some(info) = update.info {
            self.emit_peer(info);
        }
        if update.is_new {
            let link = self.routes.lock().ok().and_then(|r| r.direct_link(peer_id));
            match link.and_then(|l| l.radio()) {
                // LoRa neighbours get the segment's shared announce.
                Some(radio) => self.lora_announce_soon(radio),
                None => self.send_announce_to(peer_id),
            }
            if self.burst.lock().is_ok_and(|mut b| b.peer_appeared(Instant::now())) {
                self.beacon_kick.notify_one();
            }
            self.outbox_kick.notify_one();
        }
    }

    /// Tells direct neighbours on 0.5.2 or later that we are stopping. True when any was told.
    fn say_goodbye(&self) -> bool {
        let Some(frame) = transport::encode_wire(&Wire::Bye { peer_id: self.id.clone() }) else { return false };
        let targets: Vec<LinkTarget> = match self.routes.lock() {
            Ok(r) => r
                .neighbors()
                .into_iter()
                .filter(|(id, link)| {
                    link.radio().is_none()
                        && r.info(id).is_some_and(|i| crate::mesh::understands_bye(&i.app_version))
                })
                .map(|(_, link)| link)
                .collect(),
            Err(_) => return false,
        };
        for t in &targets {
            self.links.send(*t, frame.clone(), Priority::High);
        }
        !targets.is_empty()
    }

    /// A neighbour said goodbye on its own link (`ip` of its TCP connection, or its Bluetooth
    /// `ble` link): it goes now, with everything routed through it.
    fn on_bye(&self, peer: &str, ip: Option<IpAddr>, ble: Option<u32>) {
        let dropped = match self.routes.lock() {
            Ok(mut r) => r.drop_departed(peer, ip, ble, Instant::now()),
            Err(_) => return,
        };
        let Some((link, lost)) = dropped else { return };
        if let Some(l) = link {
            self.links.close_ble(l);
        }
        let changed = self.routes.lock().map(|mut r| r.take_changed()).unwrap_or_default();
        for info in changed {
            self.emit_peer(info);
        }
        self.peers_lost(lost, Gone::Goodbye);
    }

    /// Nothing listens at a neighbour's TCP address any more: it goes now unless Bluetooth or
    /// LoRa still reaches it, and its beacons are ignored for REFUSED_HOLD.
    fn on_refused(&self, addr: SocketAddr) {
        if let Ok(mut r) = self.refused_at.lock() {
            r.retain(|_, t| t.elapsed() < REFUSED_HOLD);
            r.insert(addr, Instant::now());
        }
        let dropped = match self.routes.lock() {
            Ok(mut r) => r.ip_refused(addr, Instant::now()),
            Err(_) => return,
        };
        let Some((info, lost)) = dropped else { return };
        if let Some(info) = info {
            self.emit_peer(info);
        }
        let changed = self.routes.lock().map(|mut r| r.take_changed()).unwrap_or_default();
        for info in changed {
            self.emit_peer(info);
        }
        self.peers_lost(lost, Gone::Refused);
    }

    /// True while beacons from `addr` are ignored after a refused connection.
    pub(crate) fn refused_recently(&self, addr: SocketAddr) -> bool {
        self.refused_at
            .lock()
            .map(|r| r.get(&addr).is_some_and(|t| t.elapsed() < REFUSED_HOLD))
            .unwrap_or(false)
    }

    /// A Bluetooth link ended: the peer it served is lost unless IP still reaches it.
    fn on_ble_closed(&self, link: u32) {
        let dropped = match self.routes.lock() {
            Ok(mut r) => r.drop_ble(link, Instant::now()),
            Err(_) => return,
        };
        if let Some((peer, info, lost)) = dropped {
            if let Ok(mut d) = self.ble_drops.lock() {
                if d.len() < MAX_LINK_STATS || d.contains_key(&peer) {
                    *d.entry(peer).or_insert(0) += 1;
                }
            }
            if let Some(info) = info {
                self.emit_peer(info);
            }
            let changed = self.routes.lock().map(|mut r| r.take_changed()).unwrap_or_default();
            for info in changed {
                self.emit_peer(info);
            }
            self.peers_lost(lost, Gone::BluetoothClosed);
        }
    }

    // ---------------------------------------------------------------------
    // LoRa radios
    // ---------------------------------------------------------------------

    fn on_radio_input(self: &Arc<Self>, radio: u32, input: RadioInput) {
        let now = Instant::now();
        match input {
            RadioInput::Attached(name) => {
                self.links.radios.attach(radio, &name);
                if let Ok(mut l) = self.lora.lock() {
                    l.radios.insert(radio, LoraRadio::default());
                }
            }
            RadioInput::Detached => {
                self.links.radios.detach(radio);
                if let Ok(mut l) = self.lora.lock() {
                    l.radios.remove(&radio);
                    l.asked.retain(|(r, _), _| *r != radio);
                    l.answered.retain(|(r, _), _| *r != radio);
                }
                let (changed, lost) = match self.routes.lock() {
                    Ok(mut r) => r.drop_lora(radio, now),
                    Err(_) => return,
                };
                for info in changed {
                    self.emit_peer(info);
                }
                self.peers_lost(lost, Gone::RadioDetached);
            }
            RadioInput::Data(bytes) => {
                for ev in self.links.radios.input(radio, &bytes, now) {
                    match ev {
                        RadioEvent::Ready => {
                            self.send_lora_hello(radio, lora::BROADCAST);
                            let name = self.name();
                            if let Ok(mut l) = self.lora.lock() {
                                let st = l.radios.entry(radio).or_default();
                                st.hello_at = Some(now);
                                st.hello_name = name;
                                st.announce_at = Some(now);
                                st.announce_due = Some(now + LORA_FIRST_ANNOUNCE);
                                st.announced.clear();
                            }
                        }
                        // Configuration starts again; Ready follows.
                        RadioEvent::Rebooted => {}
                        RadioEvent::HelloRequest { node } => self.answer_lora(radio, node, now),
                        RadioEvent::Frame { node, wire, .. } => self.on_lora_frame(radio, node, &wire, now),
                    }
                }
            }
        }
    }

    fn on_lora_frame(self: &Arc<Self>, radio: u32, node: u32, wire: &[u8], now: Instant) {
        let Ok(wire) = rmp_serde::from_slice::<Wire>(wire) else { return };
        if let Ok(mut r) = self.routes.lock() {
            r.touch_lora(radio, node, now);
        }
        match wire {
            // LoRa neighbours age out on their own; goodbyes aren't worth the airtime.
            // Voice never goes over LoRa.
            Wire::Bye { .. } | Wire::Voice(_) => {}
            Wire::Hello(h) => self.on_lora_hello(radio, node, h, now),
            Wire::Env(env) => {
                let peer = self.routes.lock().ok().and_then(|r| r.lora_peer(radio, node));
                // Someone we haven't heard say hello (it came up while we were away).
                let Some(peer) = peer else {
                    self.ask_lora(radio, node, now);
                    return;
                };
                if !self.guard.allow_link(&peer, self.now_ms()) {
                    return;
                }
                if let Ok(mut r) = self.routes.lock() {
                    r.touch_direct(&peer, false, now);
                }
                self.handle_envelope_via(env, Some(peer), Some(radio));
            }
        }
    }

    fn on_lora_hello(self: &Arc<Self>, radio: u32, node: u32, h: Hello, now: Instant) {
        let peer = h.peer_id;
        if peer == self.id || !valid_peer_id(&peer) {
            return;
        }
        let update = match self.routes.lock() {
            Ok(mut r) => {
                let (meta, status) = r.lora_hello_details(&peer, &h.meta, &h.status);
                r.upsert_link(&peer, &h.name, &meta, &status, DirectLink::Lora { radio, node }, now)
            }
            Err(_) => return,
        };
        let is_new = update.is_new;
        self.apply_direct_update(&peer, update);
        if is_new {
            // It may not know us yet either.
            self.answer_lora(radio, node, now);
        }
    }

    /// Sends our hello to one LoRa node, at most once a minute per node.
    fn answer_lora(&self, radio: u32, node: u32, now: Instant) {
        let due = self.lora.lock().map(|mut l| rate_ok(&mut l.answered, (radio, node), now)).unwrap_or(false);
        if due {
            self.send_lora_hello(radio, node);
        }
    }

    /// Asks a LoRa node for its hello, at most once a minute per node.
    fn ask_lora(&self, radio: u32, node: u32, now: Instant) {
        let due = self.lora.lock().map(|mut l| rate_ok(&mut l.asked, (radio, node), now)).unwrap_or(false);
        if due {
            self.links.radios.request_hello(radio, node);
        }
    }

    /// A hello slimmed for LoRa: no device details or status (announces carry status).
    fn send_lora_hello(&self, radio: u32, to: u32) {
        let hello = Hello {
            peer_id: self.id.clone(),
            name: self.name(),
            port: self.port,
            meta: DeviceMeta { app: self.meta.app.clone(), ..DeviceMeta::default() },
            status: PeerStatus::default(),
        };
        if let Ok(body) = rmp_serde::to_vec(&Wire::Hello(hello)) {
            self.links.radios.send(radio, to, &body, Priority::Low);
        }
    }

    /// Announces to `radio`'s LoRa nodes soon (a new one joined).
    fn lora_announce_soon(&self, radio: u32) {
        if let Ok(mut l) = self.lora.lock() {
            if let Some(st) = l.radios.get_mut(&radio) {
                let at = Instant::now() + LORA_ANNOUNCE_SETTLE;
                st.announce_due = Some(st.announce_due.map_or(at, |d| d.min(at)));
            }
        }
    }

    /// Periodic LoRa traffic: hellos (and renames), and the segment announce when it is due or
    /// what we reach changed.
    fn lora_timers(&self, now: Instant) {
        let due = {
            let Ok(mut l) = self.lora.lock() else { return };
            let due = l.timers_at.is_none_or(|t| now.saturating_duration_since(t) >= LORA_TIMERS);
            if due {
                l.timers_at = Some(now);
                l.asked.retain(|_, t| now.saturating_duration_since(*t) < LORA_ASK_GAP);
                l.answered.retain(|_, t| now.saturating_duration_since(*t) < LORA_ASK_GAP);
            }
            due
        };
        if !due {
            return;
        }
        let name = self.name();
        for radio in self.links.radios.ids() {
            if !self.links.radios.is_ready(radio) {
                continue;
            }
            let peers = self.routes.lock().map(|r| r.segment_announce(radio)).unwrap_or_default();
            let sig: Vec<(String, u8, bool)> = peers.iter().map(|p| (p.id.clone(), p.hops, p.slow)).collect();
            let (hello, announce) = {
                let Ok(mut l) = self.lora.lock() else { return };
                let st = l.radios.entry(radio).or_default();
                let since = |t: Option<Instant>| t.map_or(Duration::MAX, |t| now.saturating_duration_since(t));
                let hello = since(st.hello_at) >= LORA_HELLO_EVERY
                    || (st.hello_name != name && since(st.hello_at) >= LORA_RENAME_GAP);
                if hello {
                    st.hello_at = Some(now);
                    st.hello_name = name.clone();
                }
                if st.announced != sig && st.announce_due.is_none() {
                    st.announce_due = Some(now + LORA_ANNOUNCE_SETTLE);
                }
                let announce =
                    since(st.announce_at) >= LORA_ANNOUNCE_EVERY || st.announce_due.is_some_and(|d| now >= d);
                if announce {
                    st.announce_at = Some(now);
                    st.announce_due = None;
                    st.announced = sig;
                }
                (hello, announce)
            };
            if hello {
                self.send_lora_hello(radio, lora::BROADCAST);
            }
            // Nothing behind us: LoRa nodes know us from our hello.
            if announce && !peers.is_empty() {
                self.send_segment_announce(radio, peers);
            }
        }
    }

    /// One announce for every TerraLink node on the radio, cut down until it fits LoRa.
    fn send_segment_announce(&self, radio: u32, mut peers: Vec<crate::mesh::AnnouncedPeer>) {
        let status = Some(self.status());
        loop {
            let env = self.new_envelope(None, 1, Body::Announce { peers: peers.clone(), status: status.clone() });
            let Ok(body) = rmp_serde::to_vec(&Wire::Env(env.clone())) else { return };
            if lora::fits(&body) || peers.is_empty() {
                self.mark_seen(&env.id);
                self.links.radios.send(radio, lora::BROADCAST, &body, Priority::Low);
                return;
            }
            peers.truncate(peers.len() / 2);
        }
    }

    // ---------------------------------------------------------------------
    // Pinned sites
    // ---------------------------------------------------------------------

    /// Says hello to pinned sites that aren't answering over IP.
    fn dial_pinned(&self) {
        let now = Instant::now();
        let addrs: Vec<SocketAddr> = self
            .pinned
            .lock()
            .map(|p| {
                p.iter()
                    .filter(|x| x.dialed.is_none_or(|t| now.saturating_duration_since(t) >= PIN_REDIAL))
                    .map(|x| x.addr)
                    .collect()
            })
            .unwrap_or_default();
        for addr in addrs {
            let up = self
                .routes
                .lock()
                .ok()
                .and_then(|r| r.ip_neighbor_at(addr))
                .is_some_and(|(_, _, fresh)| fresh);
            if up {
                continue;
            }
            if let Ok(mut p) = self.pinned.lock() {
                if let Some(x) = p.iter_mut().find(|x| x.addr == addr) {
                    x.dialed = Some(now);
                }
            }
            self.links.send_hello(LinkTarget::Tcp(addr));
        }
    }

    fn send_announce_to(&self, neighbor: &str) {
        let (peers, link) = match self.routes.lock() {
            Ok(r) => (r.announce_for(neighbor), r.direct_link(neighbor)),
            Err(_) => return,
        };
        // LoRa neighbours share one announce per radio (see `lora_timers`).
        let Some(link) = link.filter(|l| l.radio().is_none()) else { return };
        let status = Some(self.status());
        let env = self.new_envelope(Some(neighbor.to_string()), 1, Body::Announce { peers, status });
        self.mark_seen(&env.id);
        if let Some(frame) = transport::encode_wire(&Wire::Env(env)) {
            self.links.send(link, frame, Priority::Low);
        }
    }

    fn new_envelope(&self, dst: Option<String>, ttl: u8, body: Body) -> Envelope {
        Envelope {
            id: random_bytes::<16>().to_vec(),
            src: self.id.clone(),
            dst,
            ttl,
            hops: 0,
            body,
        }
    }

    fn mark_seen(&self, id: &[u8]) -> bool {
        let Ok(key) = <[u8; 16]>::try_from(id) else { return false };
        self.seen.lock().map(|mut s| s.insert(key)).unwrap_or(false)
    }

    fn originate(&self, dst: Option<String>, body: Body) {
        let env = self.new_envelope(dst, DEFAULT_TTL, body);
        self.mark_seen(&env.id);
        self.dispatch(&env, None, None);
    }

    /// Sends an envelope towards its destination, or floods it. Floods go out once per LoRa
    /// radio (one broadcast reaches every TerraLink node on it), never back onto the radio
    /// they came in on, and unicasts without a route don't flood onto LoRa at all.
    fn dispatch(&self, env: &Envelope, exclude: Option<&str>, from_radio: Option<u32>) {
        let Some(frame) = transport::encode_wire(&Wire::Env(env.clone())) else { return };
        let prio = match &env.body {
            Body::Broadcast(_) => Priority::Mid,
            Body::Announce { .. } => Priority::Low,
            _ => Priority::High,
        };
        let targets = match self.routes.lock() {
            Ok(r) => match env.dst.as_deref() {
                Some(d) => match r.next_hop(d) {
                    Some((hop, link)) if Some(hop.as_str()) != exclude => vec![link],
                    _ => r.neighbors_except(exclude).into_iter().filter(|l| l.radio().is_none()).collect(),
                },
                None => r.neighbors_except(exclude),
            },
            Err(_) => return,
        };
        let mut cast = HashSet::new();
        for link in targets {
            let link = match link {
                LinkTarget::Lora { radio, .. } if env.dst.is_none() => LinkTarget::LoraCast(radio),
                l => l,
            };
            if let LinkTarget::LoraCast(radio) = link {
                if Some(radio) == from_radio || !cast.insert(radio) {
                    continue;
                }
            }
            self.links.send(link, frame.clone(), prio);
        }
    }

    fn handle_envelope(self: &Arc<Self>, env: Envelope, from: Option<String>) {
        self.handle_envelope_via(env, from, None);
    }

    /// `handle_envelope` for an envelope that arrived on LoRa radio `radio`.
    fn handle_envelope_via(self: &Arc<Self>, env: Envelope, from: Option<String>, radio: Option<u32>) {
        if !self.mark_seen(&env.id) || env.src == self.id || !valid_peer_id(&env.src) {
            return;
        }
        let now = self.now_ms();
        // Limits are keyed by (link, source): a forged `src` can only exhaust its own link's budget.
        let key = format!("{}|{}", from.as_deref().unwrap_or(""), env.src);
        let blocked = self.guard.is_blocked(&env.src);
        if let Body::Broadcast(b) = &env.body {
            // Only correctly signed broadcasts are delivered or relayed; replays under a new
            // envelope id are dropped by message id; floods are capped per source.
            if env.dst.is_some()
                || !verify_broadcast(&env.src, &b.ed_pub, &b.sig, &b.message_id, &b.sender_name, &b.text, b.ts)
            {
                return;
            }
            if let Ok(u) = Uuid::parse_str(&b.message_id) {
                if !self.mark_seen(u.as_bytes()) {
                    return;
                }
            }
            if !self.guard.is_trusted(&env.src) && !self.guard.allow_broadcast(&key, now) {
                return;
            }
        }
        match env.dst.as_deref() {
            // Personal block: nothing from a blocked peer reaches this user.
            Some(d) if d == self.id => {
                if !blocked {
                    self.deliver(env);
                }
            }
            Some(_) => {
                if self.guard.allow_relay(&key, now) {
                    self.forward(env, from, radio);
                }
            }
            None => {
                if !blocked {
                    self.deliver(env.clone());
                }
                self.forward(env, from, radio);
            }
        }
    }

    fn forward(&self, mut env: Envelope, from: Option<String>, from_radio: Option<u32>) {
        if env.ttl <= 1 {
            return;
        }
        env.ttl -= 1;
        env.hops = env.hops.saturating_add(1);
        self.dispatch(&env, from.as_deref(), from_radio);
    }

    fn deliver(self: &Arc<Self>, env: Envelope) {
        let src = env.src;
        let hops = env.hops.saturating_add(1);
        match env.body {
            Body::Handshake { stage, data } => {
                if stage == 1 && !self.guard.allow_handshake(&src, self.now_ms()) {
                    return;
                }
                self.on_handshake(src, stage, &data)
            }
            Body::Secure { data } => match self.crypto.decrypt(&src, &data) {
                Ok(plain) => {
                    if let Ok(p) = rmp_serde::from_slice::<SecurePayload>(&plain) {
                        self.on_secure(src, hops, p);
                    }
                }
                Err(DecryptError::Replay) => {}
                Err(_) => self.originate(Some(src), Body::SessionReset),
            },
            Body::SessionReset => {
                self.crypto.drop_session(&src);
                self.outbox_kick.notify_one();
            }
            Body::Broadcast(b) => self.on_broadcast(src, hops, b),
            Body::Announce { peers, status } => {
                let changed = match self.routes.lock() {
                    Ok(mut r) => r.apply_announce(&src, &peers, status.as_ref(), Instant::now()),
                    Err(_) => return,
                };
                let any = !changed.is_empty();
                for info in changed {
                    self.emit_peer(info);
                }
                if any {
                    self.outbox_kick.notify_one();
                }
            }
        }
    }

    // ---------------------------------------------------------------------
    // Noise sessions
    // ---------------------------------------------------------------------

    fn on_handshake(&self, src: String, stage: u8, data: &[u8]) {
        match self.crypto.on_handshake(&src, stage, data) {
            Ok(HsStep::Reply(stage, bytes)) => {
                self.originate(Some(src), Body::Handshake { stage, data: bytes })
            }
            Ok(HsStep::ReplyEstablished(stage, bytes)) => {
                self.originate(Some(src.clone()), Body::Handshake { stage, data: bytes });
                self.session_established(src);
            }
            Ok(HsStep::Established) => self.session_established(src),
            Ok(HsStep::Ignore) | Err(_) => {}
        }
    }

    fn session_established(&self, peer: String) {
        if let Some(key) = self.crypto.remote_identity(&peer) {
            self.remember_key(&peer, &key);
        }
        let _ = self.session_events.send(peer);
        self.outbox_kick.notify_one();
    }

    async fn ensure_session(self: &Arc<Self>, peer: &str) -> Result<(), TerraLinkError> {
        if self.crypto.has_session(peer) {
            return Ok(());
        }
        let mut rx = self.session_events.subscribe();
        if self.crypto.has_session(peer) {
            return Ok(());
        }
        let started = Instant::now();
        let initiated = match self.crypto.initiate(peer)? {
            Some(msg1) => {
                self.originate(Some(peer.to_string()), Body::Handshake { stage: 1, data: msg1 });
                true
            }
            None => false,
        };
        let wait = async {
            loop {
                match rx.recv().await {
                    Ok(id) if id == peer => return,
                    Err(broadcast::error::RecvError::Closed) => return,
                    _ => {
                        if self.crypto.has_session(peer) {
                            return;
                        }
                    }
                }
            }
        };
        let slow = self.routes.lock().map(|r| r.is_slow(peer)).unwrap_or(false);
        let _ = timeout(if slow { SLOW_SESSION_TIMEOUT } else { SESSION_TIMEOUT }, wait).await;
        if self.crypto.has_session(peer) {
            if initiated {
                // msg1 → msg2 is one network round trip (plus a little crypto).
                self.record_rtt(peer, started.elapsed());
            }
            Ok(())
        } else {
            Err(TerraLinkError::CryptoFailure)
        }
    }

    async fn send_secure(self: &Arc<Self>, peer: &str, payload: &SecurePayload) -> Result<(), TerraLinkError> {
        self.ensure_session(peer).await?;
        let plain = rmp_serde::to_vec(payload).map_err(|_| TerraLinkError::NetworkFailure)?;
        let data = self.crypto.encrypt(peer, &plain)?;
        self.originate(Some(peer.to_string()), Body::Secure { data });
        Ok(())
    }

    fn record_rtt(&self, peer: &str, rtt: Duration) {
        if rtt > RTT_SAMPLE_MAX {
            return;
        }
        // A slow round trip can cost a signal bar: show it.
        let info = self.routes.lock().ok().and_then(|mut r| {
            let before = r.bars(peer);
            r.record_rtt(peer, rtt.as_secs_f32() * 1000.0);
            r.info(peer).filter(|i| i.signal_bars != before)
        });
        if let Some(info) = info {
            self.emit_peer(info);
        }
    }

    fn spawn_secure(self: &Arc<Self>, peer: String, payload: SecurePayload) {
        let me = self.clone();
        self.rt.spawn(async move {
            let _ = me.send_secure(&peer, &payload).await;
        });
    }

    // ---------------------------------------------------------------------
    // Messaging
    // ---------------------------------------------------------------------

    fn validate_text(text: &str) -> Result<String, TerraLinkError> {
        let t = text.trim();
        if t.is_empty() || t.len() > MAX_TEXT_BYTES {
            return Err(TerraLinkError::InvalidInput);
        }
        Ok(t.to_string())
    }

    fn send_direct(self: &Arc<Self>, peer_id: &str, text: &str) -> Result<String, TerraLinkError> {
        if self.is_stopped() {
            return Err(TerraLinkError::NotRunning);
        }
        if !valid_peer_id(peer_id) || peer_id == self.id {
            return Err(TerraLinkError::PeerNotFound);
        }
        let text = Self::validate_text(text)?;
        if text.len() > MAX_LORA_TEXT_BYTES && self.routes.lock().map(|r| r.is_slow(peer_id)).unwrap_or(false) {
            return Err(TerraLinkError::TooLongForLora);
        }
        let msg = ChatMessage {
            message_id: Uuid::new_v4().to_string(),
            sender_id: self.id.clone(),
            sender_name: self.name(),
            recipient_id: Some(peer_id.to_string()),
            text,
            timestamp_epoch: now_epoch(),
            hops: 0,
            is_outgoing: true,
            status: DeliveryStatus::Pending,
            call: None,
            is_request: false,
        };
        self.store.insert_message(&msg)?;
        let id = msg.message_id.clone();
        self.handler.on_message_received(msg);
        self.outbox_kick.notify_one();
        Ok(id)
    }

    fn send_broadcast(self: &Arc<Self>, text: &str) -> Result<String, TerraLinkError> {
        if self.is_stopped() {
            return Err(TerraLinkError::NotRunning);
        }
        let text = Self::validate_text(text)?;
        let message_id = Uuid::new_v4().to_string();
        let ts = now_epoch();
        let sig = self
            .crypto
            .identity
            .sign(&broadcast_signing_input(&message_id, &self.name(), &text, ts));
        let msg = ChatMessage {
            message_id: message_id.clone(),
            sender_id: self.id.clone(),
            sender_name: self.name(),
            recipient_id: None,
            text: text.clone(),
            timestamp_epoch: ts,
            hops: 0,
            is_outgoing: true,
            status: DeliveryStatus::Sent,
            call: None,
            is_request: false,
        };
        self.store.insert_message(&msg)?;
        self.originate(
            None,
            Body::Broadcast(BroadcastMsg {
                message_id: message_id.clone(),
                sender_name: self.name(),
                text,
                ts,
                ed_pub: self.crypto.identity.ed_public.to_vec(),
                sig: sig.to_vec(),
            }),
        );
        self.handler.on_message_received(msg);
        Ok(message_id)
    }

    fn on_broadcast(&self, src: String, hops: u8, b: BroadcastMsg) {
        // The signature was verified in `handle_envelope` before delivery.
        if b.text.is_empty() || b.text.len() > MAX_TEXT_BYTES {
            return;
        }
        if let Ok(key) = <[u8; 32]>::try_from(b.ed_pub.as_slice()) {
            self.remember_key(&src, &key);
        }
        let msg = ChatMessage {
            message_id: b.message_id,
            sender_id: src,
            sender_name: clean_name(&b.sender_name),
            recipient_id: None,
            text: b.text,
            timestamp_epoch: b.ts,
            hops,
            is_outgoing: false,
            status: DeliveryStatus::Delivered,
            call: None,
            is_request: false,
        };
        if self.store.insert_message(&msg).unwrap_or(false) {
            self.handler.on_message_received(msg);
        }
    }

    fn on_secure(self: &Arc<Self>, src: String, hops: u8, payload: SecurePayload) {
        match payload {
            SecurePayload::Chat {
                message_id,
                sender_name,
                text,
                ts,
            } => {
                let chat = BatchedChat { message_id, sender_name, text, ts };
                if self.accept_chat(&src, hops, &chat) {
                    self.spawn_secure(src, SecurePayload::Ack { message_id: chat.message_id });
                }
            }
            SecurePayload::Batch { chats } => {
                let message_ids: Vec<String> = chats
                    .into_iter()
                    .take(MAX_BATCH)
                    .filter(|c| self.accept_chat(&src, hops, c))
                    .map(|c| c.message_id)
                    .collect();
                if !message_ids.is_empty() {
                    self.spawn_secure(src, SecurePayload::Acks { message_ids });
                }
            }
            SecurePayload::Ack { message_id } => self.on_ack(&src, message_id),
            SecurePayload::Acks { message_ids } => {
                for id in message_ids.into_iter().take(MAX_BATCH) {
                    self.on_ack(&src, id);
                }
            }
            SecurePayload::Read { message_ids } => {
                for id in message_ids.into_iter().take(MAX_RECEIPTS as usize) {
                    if self.store.set_status(&id, DeliveryStatus::Read, Some(&src)) {
                        self.handler.on_message_status(id, DeliveryStatus::Read);
                    }
                }
            }
            SecurePayload::Signal(sig) => self.on_call_signal(src, sig),
        }
    }

    /// Stores an incoming direct message. True when it should be acknowledged: always for a valid
    /// message, even one already stored, since the previous receipt may have been lost.
    fn accept_chat(&self, src: &str, hops: u8, chat: &BatchedChat) -> bool {
        if chat.text.is_empty() || chat.text.len() > MAX_TEXT_BYTES {
            return false;
        }
        // Retries of stored messages are re-acknowledged without spending tokens. Over the
        // limit: no ACK, so the sender's outbox retries after its backoff (natural throttling).
        if !self.store.message_exists(&chat.message_id)
            && self.guard.allow_message(src, self.now_ms()) != Verdict::Allow
        {
            return false;
        }
        let request = self.guard.trusted_only() && !self.guard.is_trusted(src);
        let msg = ChatMessage {
            message_id: chat.message_id.clone(),
            sender_id: src.to_string(),
            sender_name: clean_name(&chat.sender_name),
            recipient_id: Some(self.id.clone()),
            text: chat.text.clone(),
            timestamp_epoch: chat.ts,
            hops,
            is_outgoing: false,
            status: DeliveryStatus::Delivered,
            call: None,
            is_request: request,
        };
        if self.store.insert_message(&msg).unwrap_or(false) {
            if request {
                self.store.mark_request(src, &msg.sender_name, now_epoch());
            }
            self.handler.on_message_received(msg);
        }
        true
    }

    fn on_ack(&self, src: &str, message_id: String) {
        let sent = self.pending_rtt.lock().ok().and_then(|mut p| p.remove(&message_id));
        if let Some((peer, at)) = sent {
            if peer == src {
                self.record_rtt(src, at.elapsed());
            }
        }
        if self.store.set_status(&message_id, DeliveryStatus::Delivered, Some(src)) {
            self.handler.on_message_status(message_id, DeliveryStatus::Delivered);
        }
    }

    /// Read receipts owed to peers that are reachable now. A peer whose build can't take them
    /// never gets them.
    fn send_receipts(self: &Arc<Self>) {
        if !self.read_receipts.load(Ordering::Relaxed) {
            return;
        }
        for peer in self.store.receipt_peers() {
            let app = match self.routes.lock() {
                Ok(r) => r.info(&peer).map(|i| i.app_version),
                Err(_) => return,
            };
            let Some(app) = app else { continue }; // not reachable: wait
            let ids = self.store.pending_receipts(&peer, MAX_RECEIPTS);
            if !crate::mesh::understands_read(&app) {
                self.store.receipts_done(&ids);
                continue;
            }
            let me = self.clone();
            self.rt.spawn(async move {
                let payload = SecurePayload::Read { message_ids: ids.clone() };
                if me.send_secure(&peer, &payload).await.is_ok() {
                    me.store.receipts_done(&ids);
                }
            });
        }
    }

    fn run_outbox(self: &Arc<Self>) {
        if self.is_stopped() {
            return;
        }
        self.send_receipts();
        let now = now_epoch();
        // Due messages per recipient, oldest first.
        let mut due: Vec<(String, Vec<OutboxItem>)> = Vec::new();
        for item in self.store.outbox(64) {
            if now.saturating_sub(item.queued_at) > MESSAGE_EXPIRY_SECS || item.attempts >= MAX_ATTEMPTS {
                if self.store.set_status(&item.message_id, DeliveryStatus::Failed, None) {
                    self.handler
                        .on_message_status(item.message_id.clone(), DeliveryStatus::Failed);
                }
                continue;
            }
            if self.guard.is_blocked(&item.recipient_id) {
                continue; // paused while blocked
            }
            let (reachable, slow) = self
                .routes
                .lock()
                .map(|r| (r.contains(&item.recipient_id), r.is_slow(&item.recipient_id)))
                .unwrap_or((false, false));
            if !reachable {
                continue; // store-and-forward: wait until a route appears
            }
            let backoff = if slow { SLOW_BACKOFF_SECS } else { (10 * u64::from(item.attempts)).min(60) };
            if item.attempts > 0 && now < item.last_attempt + backoff {
                continue;
            }
            self.store.mark_attempt(&item.message_id, now);
            match due.iter_mut().find(|(peer, _)| *peer == item.recipient_id) {
                Some((_, items)) => items.push(item),
                None => due.push((item.recipient_id.clone(), vec![item])),
            }
        }
        for (peer, items) in due {
            if items.iter().any(|i| i.attempts > 0 && i.attempts % 3 == 0) {
                self.crypto.drop_session(&peer); // force a fresh handshake
            }
            if items.len() > 1 && self.takes_batches(&peer) {
                for batch in batches(items) {
                    self.send_queued(peer.clone(), batch);
                }
            } else {
                for item in items {
                    self.send_queued(peer.clone(), vec![item]);
                }
            }
        }
    }

    /// True when `peer` understands `SecurePayload::Batch` and isn't behind LoRa (where messages
    /// stay one per packet train).
    fn takes_batches(&self, peer: &str) -> bool {
        self.routes.lock().is_ok_and(|r| {
            !r.is_slow(peer) && r.info(peer).is_some_and(|i| crate::mesh::understands_batch(&i.app_version))
        })
    }

    /// Sends queued messages to `peer`: one as `Chat`, several as one `Batch`.
    fn send_queued(self: &Arc<Self>, peer: String, items: Vec<OutboxItem>) {
        let me = self.clone();
        self.rt.spawn(async move {
            let mut chats: Vec<BatchedChat> = items
                .into_iter()
                .map(|i| BatchedChat { message_id: i.message_id, sender_name: i.sender_name, text: i.text, ts: i.timestamp })
                .collect();
            let ids: Vec<String> = chats.iter().map(|c| c.message_id.clone()).collect();
            let payload = match chats.len() {
                1 => {
                    let c = chats.remove(0);
                    SecurePayload::Chat { message_id: c.message_id, sender_name: c.sender_name, text: c.text, ts: c.ts }
                }
                _ => SecurePayload::Batch { chats },
            };
            if me.send_secure(&peer, &payload).await.is_err() {
                return;
            }
            for id in ids {
                if let Ok(mut p) = me.pending_rtt.lock() {
                    if p.len() >= MAX_PENDING_RTT {
                        p.retain(|_, (_, at)| at.elapsed() < RTT_SAMPLE_MAX);
                    }
                    if p.len() < MAX_PENDING_RTT {
                        p.insert(id.clone(), (peer.clone(), Instant::now()));
                    }
                }
                if me.store.set_status(&id, DeliveryStatus::Sent, None) {
                    me.handler.on_message_status(id, DeliveryStatus::Sent);
                }
            }
        });
    }

    fn tick(self: &Arc<Self>) {
        let (lost, ble_in_use) = match self.routes.lock() {
            Ok(mut r) => {
                // IP counts as working while traffic arrives about every beacon.
                r.set_ip_window(self.peer_timeout() * 2 / 3);
                (r.prune(Instant::now(), self.peer_timeout()), r.ble_in_use())
            }
            Err(_) => return,
        };
        let changed = self.routes.lock().map(|mut r| r.take_changed()).unwrap_or_default();
        for info in changed {
            self.emit_peer(info);
        }
        self.peers_lost(lost, Gone::Quiet);
        self.dial_pinned();
        // Links of pruned, duplicate or IP-reachable peers, and links that never said hello.
        self.links.gc_ble(&ble_in_use, HELLO_TIMEOUT);
        let now = now_epoch();
        // Keep last_seen of present peers fresh (at most one write per peer per minute).
        let stale: Vec<String> = self
            .known_written
            .lock()
            .map(|mut w| {
                let ids: Vec<String> =
                    w.iter().filter(|(_, e)| e.0.elapsed() >= KNOWN_REFRESH).map(|(id, _)| id.clone()).collect();
                for id in &ids {
                    if let Some(e) = w.get_mut(id) {
                        e.0 = Instant::now();
                    }
                }
                ids
            })
            .unwrap_or_default();
        for id in stale {
            self.store.touch_known_peer(&id, now);
        }
        let neighbors: Vec<String> = self
            .routes
            .lock()
            .map(|r| r.neighbors().into_iter().map(|(id, _)| id).collect())
            .unwrap_or_default();
        for n in neighbors {
            self.send_announce_to(&n);
        }
        self.links.gc();
        if let Ok(mut p) = self.pending_rtt.lock() {
            p.retain(|_, (_, at)| at.elapsed() < RTT_SAMPLE_MAX);
        }
        self.run_outbox();

        // Ring timeout
        let expired = self
            .call
            .lock()
            .ok()
            .and_then(|c| {
                c.as_ref()
                    .filter(|s| s.phase != Phase::Connected && s.created.elapsed() > RING_TIMEOUT)
                    .map(|s| (s.peer_id.clone(), s.session_id))
            });
        if let Some((peer, sid)) = expired {
            self.spawn_secure(peer, SecurePayload::Signal(CallSignal::End { session_id: sid }));
            self.finish_call(Some(sid), CallState::Ended, EndCause::Timeout);
        }
    }

    fn peers_lost(&self, lost: Vec<String>, why: Gone) {
        if lost.is_empty() {
            return;
        }
        // A connected call outlives a closed Bluetooth link: IP often takes over (the side that
        // learns the address first closes the link), so the lost-path timer in voice_tx_loop
        // decides whether the call is really gone.
        let call_peer = self.call.lock().ok().and_then(|c| {
            c.as_ref()
                .filter(|s| !(matches!(why, Gone::BluetoothClosed) && s.connected_at.is_some()))
                .map(|s| s.peer_id.clone())
        });
        let now = now_epoch();
        for id in lost {
            if call_peer.as_deref() == Some(id.as_str()) {
                self.finish_call(None, CallState::Ended, EndCause::Lost);
            }
            self.crypto.drop_session(&id);
            let written = self.known_written.lock().ok().and_then(|mut w| w.remove(&id));
            if written.is_some() {
                self.store.touch_known_peer(&id, now);
            }
            if let Ok(mut m) = self.shown_routes.lock() {
                m.remove(&id);
            }
            if let Ok(mut d) = self.departed.lock() {
                d.retain(|g| g.id != id);
                if d.len() >= MAX_DEPARTED {
                    d.pop_front();
                }
                let name = written.map(|w| w.1).unwrap_or_else(|| id.chars().take(8).collect());
                d.push_back(Departed { id: id.clone(), name, why, at: Instant::now() });
            }
            self.handler.on_peer_lost(id);
        }
    }

    // ---------------------------------------------------------------------
    // Calls
    // ---------------------------------------------------------------------

    fn start_call(self: &Arc<Self>, peer_id: &str, mode: CallMode) -> Result<(), TerraLinkError> {
        if self.is_stopped() {
            return Err(TerraLinkError::NotRunning);
        }
        if self.guard.is_blocked(peer_id) {
            return Err(TerraLinkError::PeerNotFound);
        }
        let (path, peer_ip) = {
            let r = self.routes.lock().map_err(|_| TerraLinkError::NetworkFailure)?;
            match path_in(&r, peer_id) {
                Some(p) => (p, r.ip_of(peer_id)),
                // LoRa, or a Bluetooth peer too old for calls over Bluetooth.
                None if matches!(r.direct_link(peer_id), Some(LinkTarget::Ble(_) | LinkTarget::Lora { .. }))
                    || r.is_slow(peer_id) =>
                {
                    return Err(TerraLinkError::VoiceNeedsWifi)
                }
                None if r.contains(peer_id) => return Err(TerraLinkError::PeerNotDirect),
                None => return Err(TerraLinkError::PeerNotFound),
            }
        };
        let transport = self.transport_label(Some(path));
        let session_id = u32::from_be_bytes(random_bytes::<4>());
        let salt = random_bytes::<32>();
        {
            let mut c = self.call.lock().map_err(|_| TerraLinkError::NetworkFailure)?;
            if c.is_some() {
                return Err(TerraLinkError::CallInProgress);
            }
            *c = Some(CallSession {
                peer_id: peer_id.to_string(),
                outgoing: true,
                mode,
                phase: Phase::RingingOut,
                session_id,
                peer_ip,
                path: Some(path),
                transport,
                cipher: None,
                created: Instant::now(),
                connected_at: None,
                tx_task: None,
                remote_ringing: false,
            });
        }
        self.handler
            .on_call_state_changed(peer_id.to_string(), CallState::RingingOutgoing, mode);

        let me = self.clone();
        let peer = peer_id.to_string();
        self.rt.spawn(async move {
            let ok = me.ensure_session(&peer).await.is_ok();
            let hh = me.crypto.handshake_hash(&peer);
            let proceed = match me.call.lock() {
                Ok(mut c) => match c.as_mut() {
                    Some(s) if s.session_id == session_id && s.phase == Phase::RingingOut => {
                        if let (true, Some(hh)) = (ok, hh) {
                            s.cipher = Some(Arc::new(VoiceCipher::derive(&hh, &salt, &me.id, &peer)));
                            true
                        } else {
                            false
                        }
                    }
                    _ => return,
                },
                Err(_) => return,
            };
            let invite = SecurePayload::Signal(CallSignal::Invite {
                session_id,
                salt: salt.to_vec(),
                ptt: mode == CallMode::PushToTalk,
            });
            if !proceed || me.send_secure(&peer, &invite).await.is_err() {
                me.finish_call(Some(session_id), CallState::Ended, EndCause::Failed);
                return;
            }
            // Builds before 0.5.2 never say they ring: the invite reaching them is the best sign.
            let app = me.routes.lock().ok().and_then(|r| r.info(&peer)).map(|i| i.app_version).unwrap_or_default();
            if !crate::mesh::sends_ringing(&app) {
                me.remote_ringing(&peer, session_id);
            }
        });
        Ok(())
    }

    fn accept_call(self: &Arc<Self>) -> Result<(), TerraLinkError> {
        let (peer, sid, mode) = {
            let mut c = self.call.lock().map_err(|_| TerraLinkError::NetworkFailure)?;
            match c.as_mut() {
                Some(s) if s.phase == Phase::RingingIn => {
                    s.phase = Phase::Connected;
                    s.connected_at = Some(Instant::now());
                    (s.peer_id.clone(), s.session_id, s.mode)
                }
                _ => return Err(TerraLinkError::NoActiveCall),
            }
        };
        self.start_media(sid);
        self.handler
            .on_call_state_changed(peer.clone(), CallState::Connected, mode);
        // An answered call is wanted: the caller may redial right away.
        self.guard.call_answered(&peer);
        self.spawn_secure(peer, SecurePayload::Signal(CallSignal::Accept { session_id: sid }));
        Ok(())
    }

    fn reject_call(self: &Arc<Self>) {
        let target = self.call.lock().ok().and_then(|c| {
            c.as_ref()
                .filter(|s| s.phase == Phase::RingingIn)
                .map(|s| (s.peer_id.clone(), s.session_id))
        });
        if let Some((peer, sid)) = target {
            self.spawn_secure(peer, SecurePayload::Signal(CallSignal::Reject { session_id: sid }));
            self.finish_call(Some(sid), CallState::Ended, EndCause::Local);
        }
    }

    fn end_call(self: &Arc<Self>) {
        let target = self
            .call
            .lock()
            .ok()
            .and_then(|c| c.as_ref().map(|s| (s.peer_id.clone(), s.session_id, s.phase == Phase::RingingIn)));
        if let Some((peer, sid, ringing_in)) = target {
            if ringing_in {
                // Hanging up an unanswered incoming call is a decline.
                return self.reject_call();
            }
            if !self.is_stopped() {
                self.spawn_secure(peer, SecurePayload::Signal(CallSignal::End { session_id: sid }));
            }
            self.finish_call(Some(sid), CallState::Ended, EndCause::Local);
        }
    }

    fn set_ptt(self: &Arc<Self>, active: bool) {
        let target = self.call.lock().ok().and_then(|c| {
            c.as_ref()
                .filter(|s| s.phase == Phase::Connected && s.mode == CallMode::PushToTalk)
                .map(|s| (s.peer_id.clone(), s.session_id))
        });
        if let Some((peer, sid)) = target {
            if self.ptt_tx.swap(active, Ordering::Relaxed) != active {
                let sig = if active {
                    CallSignal::PttStart { session_id: sid }
                } else {
                    CallSignal::PttStop { session_id: sid }
                };
                self.spawn_secure(peer, SecurePayload::Signal(sig));
            }
        }
    }

    /// Ends the active call (if it matches `sid`), notifies the UI and writes a call-history entry.
    fn finish_call(&self, sid: Option<u32>, state: CallState, cause: EndCause) {
        let taken = match self.call.lock() {
            Ok(mut c) => {
                if c.as_ref().is_some_and(|s| sid.is_none_or(|x| x == s.session_id)) {
                    c.take()
                } else {
                    None
                }
            }
            Err(_) => None,
        };
        if let Some(s) = taken {
            if let Some(t) = s.tx_task {
                t.abort();
            }
            if let Some(VoicePath::Ble(link)) = s.path {
                self.links.set_ble_realtime(link, false);
            }
            self.audio.deactivate();
            self.ptt_tx.store(false, Ordering::Relaxed);
            let (outcome, secs) = match s.connected_at {
                Some(t) => (CallOutcome::Completed, t.elapsed().as_secs().min(u32::MAX as u64) as u32),
                None if s.outgoing => (
                    match cause {
                        EndCause::Remote if state == CallState::Rejected => CallOutcome::Declined,
                        EndCause::Local => CallOutcome::Cancelled,
                        EndCause::Remote | EndCause::Timeout => CallOutcome::NoAnswer,
                        EndCause::Lost | EndCause::Failed => CallOutcome::Failed,
                    },
                    0,
                ),
                None => (
                    if cause == EndCause::Local { CallOutcome::Declined } else { CallOutcome::Missed },
                    0,
                ),
            };
            // The history entry first: whoever hears the call end can already read it.
            self.record_call(&s.peer_id, s.outgoing, s.mode, outcome, secs);
            self.handler.on_call_state_changed(s.peer_id.clone(), state, s.mode);
        }
    }

    /// Stores a local call-history entry in the peer's conversation and shows it in the UI.
    fn record_call(&self, peer: &str, outgoing: bool, mode: CallMode, outcome: CallOutcome, secs: u32) {
        let kind = match mode {
            CallMode::FullDuplex => "voice call",
            CallMode::PushToTalk => "walkie-talkie call",
        };
        let text = match outcome {
            CallOutcome::Completed => {
                let label = if mode == CallMode::PushToTalk { "Walkie-talkie call" } else { "Voice call" };
                format!("{label} · {:02}:{:02}", secs / 60, secs % 60)
            }
            CallOutcome::Declined if outgoing => format!("Declined {kind}"),
            CallOutcome::Declined => format!("You declined a {kind}"),
            CallOutcome::Missed => format!("Missed {kind}"),
            CallOutcome::Cancelled => format!("Cancelled {kind}"),
            CallOutcome::NoAnswer => format!("No answer · {kind}"),
            CallOutcome::Failed => format!("{} failed", if mode == CallMode::PushToTalk { "Walkie-talkie call" } else { "Voice call" }),
        };
        let peer_name = self
            .routes
            .lock()
            .ok()
            .and_then(|r| r.info(peer).map(|p| p.display_name))
            .unwrap_or_else(|| format!("Peer {}", &peer[..peer.len().min(6)]));
        let msg = ChatMessage {
            message_id: Uuid::new_v4().to_string(),
            sender_id: if outgoing { self.id.clone() } else { peer.to_string() },
            sender_name: if outgoing { self.name() } else { peer_name },
            recipient_id: Some(if outgoing { peer.to_string() } else { self.id.clone() }),
            text,
            timestamp_epoch: now_epoch(),
            hops: 1,
            is_outgoing: outgoing,
            status: DeliveryStatus::Delivered,
            call: Some(CallRecord { mode, outcome, duration_secs: secs }),
            is_request: false,
        };
        if self.store.insert_message(&msg).unwrap_or(false) {
            self.handler.on_message_received(msg);
        }
    }

    fn on_call_signal(self: &Arc<Self>, src: String, sig: CallSignal) {
        match sig {
            CallSignal::Invite { session_id, salt, ptt } => {
                // Trusted-only mode refuses strangers; repeated invites are declined, not ignored,
                // so the caller sees "declined" instead of ringing into the void.
                let stranger = self.guard.trusted_only() && !self.guard.is_trusted(&src);
                if stranger || !self.guard.allow_call_invite(&src, self.now_ms()) {
                    self.spawn_secure(src, SecurePayload::Signal(CallSignal::Reject { session_id }));
                    return;
                }
                let mode = if ptt { CallMode::PushToTalk } else { CallMode::FullDuplex };
                // Callable over IP, or over a Bluetooth link when the caller supports that.
                let (path, peer_ip) =
                    self.routes.lock().map(|r| (path_in(&r, &src), r.ip_of(&src))).unwrap_or((None, None));
                let transport = self.transport_label(path);
                let hh = self.crypto.handshake_hash(&src);
                let salt: Option<[u8; 32]> = salt.as_slice().try_into().ok();
                let accepted = match (self.call.lock(), path, hh, salt) {
                    (Ok(mut c), Some(path), Some(hh), Some(salt)) if c.is_none() => {
                        *c = Some(CallSession {
                            peer_id: src.clone(),
                            outgoing: false,
                            mode,
                            phase: Phase::RingingIn,
                            session_id,
                            peer_ip,
                            path: Some(path),
                            transport,
                            cipher: Some(Arc::new(VoiceCipher::derive(&hh, &salt, &self.id, &src))),
                            created: Instant::now(),
                            connected_at: None,
                            tx_task: None,
                            remote_ringing: false,
                        });
                        true
                    }
                    _ => false,
                };
                if accepted {
                    // Tells the caller to play its ringback tone.
                    self.spawn_secure(src.clone(), SecurePayload::Signal(CallSignal::Ringing { session_id }));
                    self.handler
                        .on_call_state_changed(src, CallState::RingingIncoming, mode);
                } else {
                    // Busy (or not callable): decline automatically but keep a "missed call" entry.
                    self.spawn_secure(src.clone(), SecurePayload::Signal(CallSignal::Reject { session_id }));
                    self.record_call(&src, false, mode, CallOutcome::Missed, 0);
                }
            }
            CallSignal::Accept { session_id } => {
                let mode = match self.call.lock() {
                    Ok(mut c) => match c.as_mut() {
                        Some(s)
                            if s.peer_id == src
                                && s.session_id == session_id
                                && s.phase == Phase::RingingOut
                                && s.cipher.is_some() =>
                        {
                            s.phase = Phase::Connected;
                            s.connected_at = Some(Instant::now());
                            Some(s.mode)
                        }
                        _ => None,
                    },
                    Err(_) => None,
                };
                if let Some(mode) = mode {
                    self.start_media(session_id);
                    self.handler.on_call_state_changed(src, CallState::Connected, mode);
                }
            }
            CallSignal::Ringing { session_id } => self.remote_ringing(&src, session_id),
            CallSignal::Reject { session_id } => {
                if self.call_matches(&src, session_id) {
                    self.finish_call(Some(session_id), CallState::Rejected, EndCause::Remote);
                }
            }
            CallSignal::End { session_id } => {
                if self.call_matches(&src, session_id) {
                    self.finish_call(Some(session_id), CallState::Ended, EndCause::Remote);
                }
            }
            CallSignal::PttStart { session_id } | CallSignal::PttStop { session_id } => {
                let talking = matches!(sig, CallSignal::PttStart { .. });
                if self.call_matches(&src, session_id) {
                    self.handler.on_remote_ptt(src, talking);
                }
            }
        }
    }

    /// The callee of our outgoing call is ringing: tells the UI once, while still unanswered.
    fn remote_ringing(&self, peer: &str, sid: u32) {
        let mode = match self.call.lock() {
            Ok(mut c) => match c.as_mut() {
                Some(s)
                    if s.peer_id == peer && s.session_id == sid && s.phase == Phase::RingingOut && !s.remote_ringing =>
                {
                    s.remote_ringing = true;
                    Some(s.mode)
                }
                _ => None,
            },
            Err(_) => None,
        };
        if let Some(mode) = mode {
            self.handler.on_call_state_changed(peer.to_string(), CallState::RingingRemote, mode);
        }
    }

    fn call_matches(&self, peer: &str, sid: u32) -> bool {
        self.call
            .lock()
            .map(|c| c.as_ref().map(|s| s.peer_id == peer && s.session_id == sid).unwrap_or(false))
            .unwrap_or(false)
    }

    fn start_media(self: &Arc<Self>, sid: u32) {
        let udp = self.udp.get().cloned();
        if !self.audio.activate() {
            return;
        }
        let mut c = match self.call.lock() {
            Ok(c) => c,
            Err(_) => return,
        };
        let Some(s) = c.as_mut().filter(|s| s.session_id == sid) else { return };
        let Some(cipher) = s.cipher.clone() else { return };
        let ptt_mode = s.mode == CallMode::PushToTalk;
        self.ptt_tx.store(false, Ordering::Relaxed);
        self.muted.store(false, Ordering::Relaxed);
        let me = self.clone();
        let peer = s.peer_id.clone();
        s.tx_task = Some(self.rt.spawn(async move {
            voice_tx_loop(me, udp, cipher, sid, peer, ptt_mode).await;
        }));
    }

    /// How voice reaches `peer` now.
    fn voice_path(&self, peer: &str) -> Option<VoicePath> {
        self.routes.lock().ok().and_then(|r| path_in(&r, peer))
    }

    fn transport_label(&self, path: Option<VoicePath>) -> &'static str {
        match path {
            Some(VoicePath::Ble(link)) if self.links.ble_slow(link) => "Bluetooth Long Range",
            Some(VoicePath::Ble(_)) => "Bluetooth",
            Some(VoicePath::Udp(_)) => "Wi-Fi",
            None => "Reconnecting",
        }
    }

    /// One received voice packet (header, sealed Opus frame, tag): played if it belongs to the
    /// connected call and arrived from its peer.
    fn on_voice(&self, from: VoiceFrom, buf: &mut [u8]) {
        let n = buf.len();
        if n <= VOICE_HEADER + TAG_LEN || n > VOICE_HEADER + MAX_OPUS_BYTES + TAG_LEN {
            return;
        }
        let mut header = [0u8; VOICE_HEADER];
        header.copy_from_slice(&buf[..VOICE_HEADER]);
        let sid = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let seq = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
        let cipher = self.call.lock().ok().and_then(|c| {
            c.as_ref()
                .filter(|s| {
                    s.phase == Phase::Connected
                        && s.session_id == sid
                        && match from {
                            VoiceFrom::Udp(ip) => s.peer_ip == Some(ip),
                            VoiceFrom::Link(p) => s.peer_id == p,
                        }
                })
                .and_then(|s| s.cipher.clone())
        });
        let Some(cipher) = cipher else { return };
        if let Some(len) = cipher.open(&header, seq, &mut buf[VOICE_HEADER..]) {
            self.audio.push_packet(seq, &buf[VOICE_HEADER..VOICE_HEADER + len]);
        }
    }

    fn transmitting(&self, ptt_mode: bool) -> bool {
        !self.muted.load(Ordering::Relaxed) && (!ptt_mode || self.ptt_tx.load(Ordering::Relaxed))
    }

    fn call_stats(&self) -> Option<CallStats> {
        let c = self.call.lock().ok()?;
        let s = c.as_ref()?;
        let st = &self.audio.stats;
        let duration = s.connected_at.map(|t| t.elapsed()).unwrap_or_default();
        let secs = duration.as_secs_f32();
        let rx_bytes = st.rx_bytes.load(Ordering::Relaxed) as f32;
        Some(CallStats {
            peer_id: s.peer_id.clone(),
            mode: s.mode,
            duration_secs: duration.as_secs() as u32,
            packet_loss_pct: st.loss_pct(),
            bitrate_kbps: if secs > 0.5 { rx_bytes * 8.0 / secs / 1000.0 } else { 0.0 },
            buffer_ms: st.buffer_frames.load(Ordering::Relaxed) * 20,
            packets_sent: st.tx_packets.load(Ordering::Relaxed),
            packets_received: st.rx_packets.load(Ordering::Relaxed),
            transmitting: s.phase == Phase::Connected && self.transmitting(s.mode == CallMode::PushToTalk),
            muted: self.muted.load(Ordering::Relaxed),
            transport: s.transport.to_string(),
        })
    }
}

// -------------------------------------------------------------------------
// Runtime tasks
// -------------------------------------------------------------------------

async fn listener_loop(inner: Arc<Inner>, listener: TcpListener) {
    loop {
        match listener.accept().await {
            Ok((stream, addr)) => {
                tokio::spawn(conn_reader(inner.clone(), stream, addr));
            }
            Err(_) => sleep(Duration::from_millis(200)).await,
        }
    }
}

async fn conn_reader(inner: Arc<Inner>, stream: TcpStream, addr: SocketAddr) {
    let _ = stream.set_nodelay(true);
    let mut reader = BufReader::with_capacity(4096, stream);
    let Ok(Some(Wire::Hello(hello))) = timeout(HELLO_TIMEOUT, transport::read_wire(&mut reader)).await else {
        return;
    };
    let peer = hello.peer_id.clone();
    // It connected to us, so it listens again.
    if let Ok(mut r) = inner.refused_at.lock() {
        r.remove(&SocketAddr::new(addr.ip(), hello.port));
    }
    inner.on_neighbor_seen(hello.peer_id, hello.name, &hello.meta, &hello.status, addr.ip(), hello.port);
    while let Ok(Some(wire)) = timeout(CONN_IDLE, transport::read_wire(&mut reader)).await {
        match wire {
            Wire::Env(env) => {
                // Mesh-wide flood limit per neighbour link (fresh identities can't bypass it).
                if !inner.guard.allow_link(&peer, inner.now_ms()) {
                    continue;
                }
                if let Ok(mut r) = inner.routes.lock() {
                    r.touch_direct(&peer, true, Instant::now());
                }
                inner.handle_envelope(env, Some(peer.clone()));
            }
            Wire::Hello(h) => inner.on_neighbor_seen(h.peer_id, h.name, &h.meta, &h.status, addr.ip(), h.port),
            Wire::Bye { peer_id } if peer_id == peer => inner.on_bye(&peer, Some(addr.ip()), None),
            // Voice over IP travels as UDP.
            Wire::Bye { .. } | Wire::Voice(_) => {}
        }
    }
}

/// Reads one Bluetooth link: bytes arrive from the platform, frames go through the same path as
/// TCP. The link must say hello within HELLO_TIMEOUT; a bad frame closes it.
async fn ble_reader(inner: Arc<Inner>, link: u32, mut rx: mpsc::Receiver<Vec<u8>>) {
    let mut buf: Vec<u8> = Vec::new();
    let mut peer: Option<String> = None;
    let hello_by = tokio::time::Instant::now() + HELLO_TIMEOUT;
    'link: loop {
        let chunk = if peer.is_none() {
            match timeout_at(hello_by, rx.recv()).await {
                Ok(c) => c,
                Err(_) => break,
            }
        } else {
            rx.recv().await
        };
        let Some(chunk) = chunk else { break };
        if inner.links.ble_outgoing(link).is_none() {
            break;
        }
        buf.extend_from_slice(&chunk);
        loop {
            match transport::take_frame(&mut buf) {
                Ok(None) => break,
                Err(()) => break 'link,
                Ok(Some(Wire::Hello(h))) => {
                    // A link serves the peer that first said hello on it.
                    if peer.as_deref().is_some_and(|p| p != h.peer_id) {
                        continue;
                    }
                    peer = Some(h.peer_id.clone());
                    inner.on_ble_hello(link, h);
                }
                Ok(Some(Wire::Bye { peer_id })) => {
                    if peer.as_deref() == Some(peer_id.as_str()) {
                        inner.on_bye(&peer_id, None, Some(link));
                        break 'link;
                    }
                }
                Ok(Some(Wire::Voice(packets))) => {
                    // Before the link limit, so a call doesn't use up what chat and call
                    // signals need; voice has its own allowance.
                    let Some(p) = peer.clone() else { break 'link };
                    if !inner.guard.allow_voice(&p, inner.now_ms()) {
                        continue;
                    }
                    if let Ok(mut r) = inner.routes.lock() {
                        r.touch_direct(&p, false, Instant::now());
                    }
                    for mut pkt in packets.into_iter().take(MAX_VOICE_PER_FRAME) {
                        inner.on_voice(VoiceFrom::Link(&p), &mut pkt);
                    }
                }
                Ok(Some(Wire::Env(env))) => {
                    let Some(p) = peer.clone() else { break 'link };
                    if !inner.guard.allow_link(&p, inner.now_ms()) {
                        continue;
                    }
                    if let Ok(mut r) = inner.routes.lock() {
                        r.touch_direct(&p, false, Instant::now());
                    }
                    inner.handle_envelope(env, Some(p));
                }
            }
        }
    }
    inner.links.close_ble(link);
    inner.on_ble_closed(link);
}

/// True (and records `now`) when `key` wasn't served in the last LORA_ASK_GAP.
fn rate_ok(map: &mut HashMap<(u32, u32), Instant>, key: (u32, u32), now: Instant) -> bool {
    match map.get(&key) {
        Some(t) if now.saturating_duration_since(*t) < LORA_ASK_GAP => false,
        _ => {
            map.insert(key, now);
            true
        }
    }
}

/// Radio input in arrival order, the LoRa send pacing, and LoRa timers. Idle without radios.
async fn radio_loop(inner: Arc<Inner>, mut rx: mpsc::UnboundedReceiver<(u32, RadioInput)>) {
    let mut pace = interval(LORA_PACE);
    pace.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        if inner.links.radios.is_empty() {
            match rx.recv().await {
                Some((radio, input)) => inner.on_radio_input(radio, input),
                None => return,
            }
            continue;
        }
        tokio::select! {
            m = rx.recv() => match m {
                Some((radio, input)) => inner.on_radio_input(radio, input),
                None => return,
            },
            _ = pace.tick() => {
                let now = Instant::now();
                inner.lora_timers(now);
                inner.links.radios.pump(now);
            }
        }
    }
}

async fn maintenance_loop(inner: Arc<Inner>) {
    let mut interval_rx = inner.interval_watch();
    loop {
        tokio::select! {
            _ = sleep(inner.beacon_interval()) => inner.tick(),
            _ = inner.outbox_kick.notified() => inner.run_outbox(),
            r = interval_rx.changed() => { if r.is_err() { return; } }
        }
    }
}

/// How voice reaches `peer` in `r`: UDP while IP is how we reach it, else its Bluetooth link
/// when the peer can take voice there (0.6.0+). None for LoRa, relays and older Bluetooth peers.
fn path_in(r: &RoutingTable, peer: &str) -> Option<VoicePath> {
    match r.direct_link(peer)? {
        LinkTarget::Tcp(a) => Some(VoicePath::Udp(a)),
        LinkTarget::Ble(link) if r.app_of(peer).is_some_and(crate::mesh::understands_ble_voice) => {
            Some(VoicePath::Ble(link))
        }
        _ => None,
    }
}

/// 20 ms voice transmitter. Only runs while a call is connected.
///
/// Voice follows the route, looked up every 200 ms: UDP while IP reaches the peer, else its
/// Bluetooth link, so a call carries on when Wi-Fi comes or goes. Over Bluetooth it uses a lower
/// bitrate, and on a slow link (Long Range, or a voice queue that overflowed) a lower one still
/// with two packets per frame. With no path at all for CALL_PATH_GRACE the call ends.
async fn voice_tx_loop(
    inner: Arc<Inner>,
    udp: Option<Arc<UdpSocket>>,
    cipher: Arc<VoiceCipher>,
    sid: u32,
    peer: String,
    ptt_mode: bool,
) {
    let Some(mut enc) = VoiceEncoder::new() else {
        eprintln!("[terralink] opus encoder unavailable");
        return;
    };
    let mut ticker = interval(Duration::from_millis(20));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut seq: u32 = 0;
    let mut pcm = [0i16; FRAME_SAMPLES];
    let mut pkt = [0u8; VOICE_HEADER + MAX_OPUS_BYTES + TAG_LEN];
    let mut ticks: u32 = 0;
    let mut path: Option<VoicePath> = None;
    let mut lost_since: Option<Instant> = None;
    let mut last_drop: Option<Instant> = None;
    let mut bitrate = OPUS_BITRATE;
    let mut batch: Vec<serde_bytes::ByteBuf> = Vec::new();
    loop {
        ticker.tick().await;
        if ticks.is_multiple_of(PATH_CHECK_TICKS) {
            let now_path = inner.voice_path(&peer);
            if now_path != path {
                if let Some(VoicePath::Ble(old)) = path {
                    inner.links.set_ble_realtime(old, false);
                }
                if let Some(VoicePath::Ble(new)) = now_path {
                    inner.links.set_ble_realtime(new, true);
                }
                batch.clear();
                path = now_path;
            }
            let peer_ip = inner.routes.lock().ok().and_then(|r| r.ip_of(&peer));
            let transport = inner.transport_label(path);
            match inner.call.lock() {
                Ok(mut c) => match c.as_mut().filter(|s| s.session_id == sid) {
                    Some(s) => {
                        s.path = path;
                        s.transport = transport;
                        if peer_ip.is_some() {
                            s.peer_ip = peer_ip;
                        }
                    }
                    None => return,
                },
                Err(_) => return,
            }
            if path.is_some() {
                lost_since = None;
            } else if lost_since.get_or_insert_with(Instant::now).elapsed() >= CALL_PATH_GRACE {
                inner.spawn_secure(peer.clone(), SecurePayload::Signal(CallSignal::End { session_id: sid }));
                inner.finish_call(Some(sid), CallState::Ended, EndCause::Lost);
                return;
            }
        }
        ticks = ticks.wrapping_add(1);
        let slow = match path {
            Some(VoicePath::Ble(link)) => {
                inner.links.ble_slow(link) || last_drop.is_some_and(|t| t.elapsed() < SLOW_HOLD)
            }
            _ => false,
        };
        let want = match path {
            Some(VoicePath::Ble(_)) if slow => BLE_SLOW_BITRATE,
            Some(VoicePath::Ble(_)) => BLE_BITRATE,
            _ => OPUS_BITRATE,
        };
        if want != bitrate && enc.set_bitrate(want) {
            bitrate = want;
        }
        while inner.audio.pop_capture_frame(&mut pcm) {
            if !inner.transmitting(ptt_mode) {
                continue;
            }
            let Some(n) = enc.encode(&pcm, &mut pkt[VOICE_HEADER..VOICE_HEADER + MAX_OPUS_BYTES]) else {
                continue;
            };
            let mut header = [0u8; VOICE_HEADER];
            header[..4].copy_from_slice(&sid.to_be_bytes());
            header[4..8].copy_from_slice(&seq.to_be_bytes());
            header[8..].copy_from_slice(&seq.wrapping_mul(FRAME_SAMPLES as u32).to_be_bytes());
            let Some(sealed) = cipher.seal(&header, seq, &mut pkt[VOICE_HEADER..], n) else { continue };
            pkt[..VOICE_HEADER].copy_from_slice(&header);
            let packet = &pkt[..VOICE_HEADER + sealed];
            seq = seq.wrapping_add(1);
            match path {
                Some(VoicePath::Udp(addr)) => {
                    if let Some(u) = &udp {
                        if u.send_to(packet, addr).await.is_ok() {
                            inner.audio.stats.tx_packets.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                Some(VoicePath::Ble(link)) => {
                    batch.push(serde_bytes::ByteBuf::from(packet.to_vec()));
                    if batch.len() >= if slow { 2 } else { 1 } && !send_voice_frame(&inner, link, &mut batch) {
                        last_drop = Some(Instant::now());
                    }
                }
                None => {}
            }
        }
        // A pause (talk button released, mic muted) sends what is left of a pair at once.
        if !batch.is_empty() && !inner.transmitting(ptt_mode) {
            match path {
                Some(VoicePath::Ble(link)) => {
                    send_voice_frame(&inner, link, &mut batch);
                }
                _ => batch.clear(),
            }
        }
    }
}

/// Sends the batched voice packets as one `Wire::Voice` frame on a Bluetooth link. False when the
/// platform's voice queue was full.
fn send_voice_frame(inner: &Inner, link: u32, batch: &mut Vec<serde_bytes::ByteBuf>) -> bool {
    let count = batch.len() as u64;
    let Some(frame) = transport::encode_wire(&Wire::Voice(std::mem::take(batch))) else { return false };
    let ok = inner.links.send_ble_voice(link, &frame);
    if ok {
        inner.audio.stats.tx_packets.fetch_add(count, Ordering::Relaxed);
    }
    ok
}

/// Receives voice packets over UDP. Sleeps in the kernel when idle (no timers).
async fn voice_rx_loop(inner: Arc<Inner>, udp: Arc<UdpSocket>) {
    let mut buf = [0u8; 1500];
    loop {
        let (n, src) = match udp.recv_from(&mut buf).await {
            Ok(v) => v,
            Err(_) => {
                sleep(Duration::from_millis(20)).await;
                continue;
            }
        };
        inner.on_voice(VoiceFrom::Udp(src.ip()), &mut buf[..n]);
    }
}

/// The diagnostics as plain text, for copying into a report.
#[allow(clippy::too_many_arguments)]
fn diagnostics_report(
    name: &str,
    id: &str,
    app: &str,
    mode: &str,
    beacon_secs: u32,
    fast: bool,
    ble_links: u16,
    peers: &[PeerDiagnostics],
) -> String {
    use std::fmt::Write;
    let short = |id: &str| id.chars().take(8).collect::<String>();
    let ago = |s: u32| match s {
        0..=59 => format!("{s} s ago"),
        60..=3599 => format!("{} min ago", s / 60),
        _ => format!("{} h ago", s / 3600),
    };
    let mut out = String::new();
    let _ = writeln!(out, "TerraLink diagnostics: {name} ({}), app {app}", short(id));
    let _ = writeln!(
        out,
        "Network: {} · beacons every {beacon_secs} s{} · Bluetooth links: {ble_links}",
        if mode.is_empty() { "unknown" } else { mode },
        if fast { " (fast for now)" } else { "" },
    );
    for p in peers.iter().filter(|p| p.present) {
        let _ = writeln!(out, "\n{} ({}) · {}/3 bars · {}", p.display_name, short(&p.peer_id), p.signal_bars, p.route);
        let mut heard = format!("  heard {}", ago(p.heard_secs_ago));
        if let Some(s) = p.ip_heard_secs_ago {
            let _ = write!(heard, " · IP {}", ago(s));
        }
        if let Some(s) = p.lora_heard_secs_ago {
            let _ = write!(heard, " · LoRa {}", ago(s));
        }
        if let Some(ms) = p.rtt_ms {
            let _ = write!(heard, " · round trip {ms:.0} ms");
        }
        if p.rssi_dbm > crate::telemetry::RSSI_UNKNOWN {
            let _ = write!(heard, " · {} dBm", p.rssi_dbm);
        }
        let _ = writeln!(out, "{heard}");
        let _ = writeln!(
            out,
            "  queued {} · link restarts {} · failed connects {} · refused {} · Bluetooth drops {}",
            p.queued_messages, p.link_restarts, p.connect_failures, p.refused, p.bluetooth_drops
        );
    }
    let gone: Vec<&PeerDiagnostics> = peers.iter().filter(|p| !p.present).collect();
    if !gone.is_empty() {
        let _ = writeln!(out, "\nRecently lost:");
        for p in gone {
            let _ = writeln!(
                out,
                "  {} ({}) · {}: {} · queued {}",
                p.display_name,
                short(&p.peer_id),
                ago(p.heard_secs_ago),
                p.note,
                p.queued_messages
            );
        }
    }
    out
}

/// Splits one peer's queued messages into batches of at most `MAX_BATCH` messages and
/// `MAX_BATCH_BYTES` of text, keeping their order.
fn batches(items: Vec<OutboxItem>) -> Vec<Vec<OutboxItem>> {
    let mut out: Vec<Vec<OutboxItem>> = Vec::new();
    let mut bytes = 0;
    for item in items {
        let size = item.text.len() + item.sender_name.len();
        match out.last_mut() {
            Some(cur) if cur.len() < MAX_BATCH && bytes + size <= MAX_BATCH_BYTES => {
                bytes += size;
                cur.push(item);
            }
            _ => {
                bytes = size;
                out.push(vec![item]);
            }
        }
    }
    out
}

#[cfg(test)]
mod batch_tests {
    use super::*;

    fn item(n: usize, len: usize) -> OutboxItem {
        OutboxItem {
            message_id: format!("m{n}"),
            recipient_id: "b".into(),
            sender_name: String::new(),
            text: "x".repeat(len),
            timestamp: n as u64,
            attempts: 0,
            last_attempt: 0,
            queued_at: 0,
        }
    }

    #[test]
    fn queued_messages_split_by_count_and_size_in_order() {
        let sizes: Vec<usize> = batches((0..40).map(|n| item(n, 10)).collect()).iter().map(Vec::len).collect();
        assert_eq!(sizes, vec![16, 16, 8]);
        // 4000-byte messages: six fit in 24 KB.
        let big = batches((0..8).map(|n| item(n, 4000)).collect());
        assert_eq!(big.iter().map(Vec::len).collect::<Vec<_>>(), vec![6, 2]);
        let order: Vec<String> = big.into_iter().flatten().map(|i| i.message_id).collect();
        assert_eq!(order, (0..8).map(|n| format!("m{n}")).collect::<Vec<_>>());
    }
}
