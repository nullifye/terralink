//! The TerraLink node: owns the single-threaded Tokio runtime and wires discovery,
//! mesh routing, Noise sessions, the outbox, call signalling and the voice pipeline.
//!
//! Threading rules:
//! * Every public method returns immediately; network work is spawned onto the runtime.
//! * No internal lock is held while a `NodeEventHandler` callback runs, so platform
//!   code may call back into the core from inside a callback.

use crate::{
    alerts::{ActiveSos, AlertKind, AlertPerson, AlertState, Alerts, LoudAlert, Out, Reach, SOS_TTL},
    antispam::{AntiSpamGuard, Verdict},
    audio::{
        mix_into, AudioPipeline, VoiceEncoder, BLE_BITRATE, BLE_SLOW_BITRATE, FRAME_SAMPLES, MAX_OPUS_BYTES, MAX_STREAMS,
        OPUS_BITRATE,
    },
    clip::{self, CLIP_PART_BYTES, MAX_CLIP_PARTS, WAVEFORM_BARS},
    crypto::{
        broadcast_signing_input, digest_hex, group_open, group_seal, group_signing_input, mail_seal, mail_signing_input,
        random_bytes, verify_broadcast, verify_group_msg, verify_mail, CryptoEngine, DecryptError, HsStep, Identity,
        VoiceCipher, TAG_LEN,
    },
    groups::{Group, Notice, NoticeKind, MAX_MEMBERS},
    discovery::{self, now_epoch},
    carry::{self, CarriedItem, CarryOp, Wanted},
    lora::{self, Priority, RadioEvent},
    mesh::{
        clean_avatar, clean_meta, clean_name, understands_groups, understands_v11, understands_v12, understands_v13, understands_v8, valid_peer_id, AlertOp,
        BatchedChat, Body,
        BroadcastMsg, CallSignal, ClipPart, DeviceMeta, DirectLink, DirectUpdate, Envelope, GroupControl, GroupEnvelope,
        GroupMsg, Hello, MailInner, MailItem, MailOp, PeerStatus, RelayCall,
        RelayedVoice, RoutesUpdate, RoutingTable, SecurePayload, SeenCache, Visit, Wire, DEFAULT_TTL, MAX_NAME_CHARS, MAX_VOICE_HOPS,
        RELAY_HEADER, RELAY_MAGIC,
    },
    storage::{Arrival, CarriedRow, Deposit, MessageStore, OutboxItem},
    telemetry::safety_number,
    transport::{self, LinkEvent, LinkManager, LinkTarget, TrafficCounters, MAX_BLE_LINKS},
    CallMode, CallOutcome, CallRecord, CallState, CallStats, ChatMessage, DeliveryStatus, GroupInfo, GroupMember, GroupReceipts, LocalIdentity,
    LinkDelegate, LinkKind, MailboxUsage, MemberReceipt, MessageInfo, NodeConfig, NodeDiagnostics, NodeEventHandler, PeerDetails, PeerDiagnostics,
    PeerInfo, PingResult, PinnedSite, RadioDelegate, RadioStatus, SavedPeerRecord, SharedLocation, SoundMode, TerraLinkError,
    VoiceInfo,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    net::{IpAddr, SocketAddr},
    sync::{
        atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicU8, Ordering},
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
    time::{interval, sleep, sleep_until, timeout, timeout_at, MissedTickBehavior},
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
/// When several devices can put one flood on a LoRa mesh: how long each waits for the one before.
const LORA_TURN: Duration = Duration::from_secs(5);
const MAX_LORA_HELD: usize = 16;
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
/// On calls with 0.7.0+ peers each side sends something at least this often, even when quiet,
/// so a relay that stopped passing voice on is noticed.
const KEEPALIVE: Duration = Duration::from_millis(500);
/// Groups this device keeps at most.
const MAX_GROUPS: usize = 64;
/// How often the admin re-sends a group's update to a member that hasn't confirmed it, and how
/// often a notice that someone left or was removed is tried again.
const GROUP_RESEND: Duration = Duration::from_secs(30);
/// Group notices by (group, peer to tell), each with its last attempt.
type Notices = HashMap<(String, String), (Notice, Option<Instant>)>;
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
/// Receipts for group messages leave this long after the message, at a random moment.
const GROUP_RECEIPTS_EARLIEST: Duration = Duration::from_secs(1);
const GROUP_RECEIPTS_LATEST: Duration = Duration::from_secs(5);
/// "0" when this device doesn't keep mail for others (on by default).
const SETTING_MAILBOX: &str = "mailbox";
/// This device's profile icon (see `PeerStatus::avatar`).
const SETTING_AVATAR: &str = "avatar";
/// "0" when trusted people can't make this device sound.
const SETTING_LOUD_ALERTS: &str = "loud_alerts";
/// This device's active SOS ("id;started;latitude;longitude;accuracy"), empty when there is none.
const SETTING_SOS: &str = "sos";
const SOS_TEXT: &str = "SOS, I need help";
const SAFE_TEXT: &str = "I'm safe now";
const COMING_TEXT: &str = "I'm on my way";
/// A message waits this long for its recipient before it goes to other devices' mailboxes.
const MAIL_AFTER_SECS: u64 = 60;
/// Mail is kept this long, and a message held in a mailbox stays "held" this long.
const MAIL_EXPIRY_SECS: u64 = 7 * 24 * 3600;
/// A device that hasn't confirmed keeping a message by then is replaced.
const MAIL_ANSWER_SECS: u64 = 120;
/// A device that refused a message isn't asked to keep it again this soon.
const MAIL_REFUSED_SECS: u64 = 3600;
/// Devices a message is left with.
const MAIL_HOLDERS: usize = 2;
/// Mail handed to the recipient in one go.
const MAIL_BATCH_BYTES: usize = 48 * 1024;
/// A holder offers waiting mail to a recipient again after this.
const MAIL_REOFFER: Duration = Duration::from_secs(60);
/// A voice message that hasn't fully arrived is dropped after this.
const CLIP_PARTIAL_TTL: Duration = Duration::from_secs(600);
/// Voice messages from one sender that may be arriving at once, and their bytes so far.
const MAX_PARTIAL_CLIPS: usize = 2;
const MAX_PARTIAL_BYTES: usize = 256 * 1024;
const PING_TIMEOUT: Duration = Duration::from_secs(10);

/// A voice message arriving in parts.
struct PartialClip {
    sender: String,
    group_id: Option<String>,
    parts: Vec<Option<Vec<u8>>>,
    /// From part 0: (sent at, sender name, waveform).
    meta: Option<(u64, String, Vec<u8>)>,
    hops: u8,
    arrival: Arrival,
    created: Instant,
    bytes: usize,
}

/// What a pong tells the pinger: (hops there, hops back, how it came in).
/// Battery, charging, sound, volume and avatar, as saved for a known peer.
type KnownStatus = (u8, bool, u8, u8, u16);

type PongReply = (u8, u8, Arrival);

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

/// One other device in the call: the peer of a 1:1 call, the host for a member of a group
/// call, or one member for the host.
struct Leg {
    peer_id: String,
    /// The incoming audio stream this leg's voice plays on.
    slot: u8,
    phase: Phase,
    session_id: u32,
    /// Voice over UDP is accepted from this address (the peer's last IP).
    peer_ip: Option<IpAddr>,
    /// How voice reaches the peer now (kept by the sender).
    path: Option<VoicePath>,
    /// "Wi-Fi", "Bluetooth", "Bluetooth · 2 hops", …, for the call statistics.
    transport: String,
    cipher: Option<Arc<VoiceCipher>>,
    created: Instant,
    /// Outgoing calls: the callee's device is known to be ringing.
    remote_ringing: bool,
    /// When voice from the peer last arrived (or the leg connected).
    last_rx: Option<Instant>,
    /// The peer (0.7.0+) sends a keepalive at least every `KEEPALIVE`, so silence means the
    /// path died.
    keepalive: bool,
}

impl Leg {
    #[allow(clippy::too_many_arguments)]
    fn new(peer_id: String, slot: u8, phase: Phase, session_id: u32, peer_ip: Option<IpAddr>, path: Option<VoicePath>, transport: String, keepalive: bool) -> Self {
        Self {
            peer_id,
            slot,
            phase,
            session_id,
            peer_ip,
            path,
            transport,
            cipher: None,
            created: Instant::now(),
            remote_ringing: false,
            last_rx: None,
            keepalive,
        }
    }
}

struct CallSession {
    /// Tells this call from a later one.
    call_id: u64,
    mode: CallMode,
    /// True when this device placed the call.
    outgoing: bool,
    group_id: Option<String>,
    /// This device hosts a group call: it mixes everyone's voice for each member.
    host: bool,
    /// The peer the apps show: the other device, or the group call's host (this device's own id
    /// when it hosts).
    host_id: String,
    /// A member's view of who is in a group call, from the host.
    roster: Vec<String>,
    connected_at: Option<Instant>,
    tx_task: Option<tokio::task::JoinHandle<()>>,
    legs: Vec<Leg>,
    /// "Ringing" was shown for this outgoing call.
    ringing_shown: bool,
}

impl CallSession {
    fn leg_mut(&mut self, peer: &str, sid: u32) -> Option<&mut Leg> {
        self.legs.iter_mut().find(|l| l.peer_id == peer && l.session_id == sid)
    }

    fn connected(&self) -> impl Iterator<Item = &Leg> {
        self.legs.iter().filter(|l| l.phase == Phase::Connected)
    }

    /// Everyone in the call now, the host first.
    fn participants(&self, me: &str) -> Vec<String> {
        if self.host {
            std::iter::once(me.to_string()).chain(self.connected().map(|l| l.peer_id.clone())).collect()
        } else if self.group_id.is_some() && !self.roster.is_empty() {
            self.roster.clone()
        } else {
            vec![self.host_id.clone(), me.to_string()]
        }
    }
}

/// How a call's voice reaches the peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VoicePath {
    /// UDP to the peer's address, while IP reaches it.
    Udp(SocketAddr),
    /// `Wire::Voice` frames on the Bluetooth link to the peer.
    Ble(u32),
    /// Relayed packets by UDP to the next hop, with the route's hop count.
    RelayUdp(SocketAddr, u8),
    /// Relayed packets in `Wire::VoiceRelay` frames on the Bluetooth link to the next hop.
    RelayBle(u32, u8),
}

impl VoicePath {
    fn ble_link(self) -> Option<u32> {
        match self {
            VoicePath::Ble(l) | VoicePath::RelayBle(l, _) => Some(l),
            _ => None,
        }
    }

    fn relayed(self) -> bool {
        matches!(self, VoicePath::RelayUdp(..) | VoicePath::RelayBle(..))
    }
}

/// Where a voice packet came from.
enum VoiceFrom<'a> {
    Udp(IpAddr),
    /// The Bluetooth link of this peer.
    Link(&'a str),
    /// Relayed, from this peer.
    Relay(&'a str),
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
    /// Group chats, by id.
    groups: Mutex<HashMap<String, Group>>,
    /// When the admin last sent a group's update to a member: (group, member).
    group_sent: Mutex<HashMap<(String, String), Instant>>,
    /// Who left or was removed from which group, by (group, peer to tell), with the last attempt.
    group_notices: Mutex<Notices>,
    /// Each group as the UI last heard of it, so a change in who is reachable or callable
    /// reaches the UI too.
    groups_shown: Mutex<HashMap<String, GroupInfo>>,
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
    /// A moment is set at which the waiting receipts for group messages go out.
    group_receipts_set: AtomicBool,
    /// Senders such receipts are on their way to.
    group_receipts_out: Mutex<HashSet<String>>,
    /// Monotonic origin for the anti-spam clock.
    clock: Instant,
    /// Last known-peers write per present peer: (when, name, ip, port). Bounds DB writes.
    known_written: Mutex<HashMap<String, (Instant, String, String, u16)>>,
    /// Battery, charging, sound, volume and avatar last written to `known_peers`, per peer.
    known_status: Mutex<HashMap<String, KnownStatus>>,
    /// App version last written to `known_peers`, per peer.
    known_app: Mutex<HashMap<String, String>>,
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
    /// This device's profile icon, sent to 0.8.0+ neighbours in announces.
    avatar: AtomicU16,
    /// Keep mail for peers who are away.
    mailbox_on: AtomicBool,
    /// How long a recipient must be away before its messages go to a mailbox (tests shorten it).
    mail_after: AtomicU64,
    /// Voice messages arriving in parts, by "sender|message id".
    clips_in: Mutex<HashMap<String, PartialClip>>,
    /// Pings waiting for their pong: nonce → (peer, reply).
    pings: Mutex<HashMap<u64, (String, oneshot::Sender<PongReply>)>>,
    /// Carried messages this device misses, and who has them.
    wanted: Mutex<Wanted>,
    /// When each neighbour was last told what is carried here.
    carry_told: Mutex<HashMap<String, Instant>>,
    /// When waiting mail was last offered to each recipient.
    mail_offered: Mutex<HashMap<String, Instant>>,
    /// Ring and SOS, both ways. Never locked while `routes` is.
    alerts: Mutex<Alerts>,
    alert_kick: Notify,
    loud_alerts: AtomicBool,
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
    /// Floods waiting for their turn on a radio.
    held: Vec<HeldFlood>,
}

struct HeldFlood {
    id: Vec<u8>,
    radio: u32,
    due: Instant,
    frame: transport::Frame,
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
        let notices = store.load_notices().into_iter().map(|n| ((n.group_id.clone(), n.peer.clone()), (n, None))).collect();
        let groups: HashMap<String, Group> = store.load_groups().into_iter().map(|g| (g.id.clone(), g)).collect();
        let (blocked, trusted) = store.load_blocked_and_trusted_sets();
        let trusted_only = store.get_setting(SETTING_TRUSTED_ONLY).as_deref() == Some("1");
        let read_receipts = store.get_setting(SETTING_READ_RECEIPTS).as_deref() != Some("0");
        let loud_alerts = store.get_setting(SETTING_LOUD_ALERTS).as_deref() != Some("0");
        let mut alerts = Alerts::default();
        if let Some((id, epoch, location)) = store.get_setting(SETTING_SOS).as_deref().and_then(parse_sos) {
            // Still going on when TerraLink last stopped.
            let age = Duration::from_secs(now_epoch().saturating_sub(epoch));
            match Instant::now().checked_sub(age) {
                Some(started) if age < SOS_TTL => alerts.start_sos(started, epoch, id, location),
                _ => store.set_setting(SETTING_SOS, ""),
            }
        }
        let mailbox_on = store.get_setting(SETTING_MAILBOX).as_deref() != Some("0");
        let avatar = clean_avatar(store.get_setting(SETTING_AVATAR).and_then(|v| v.parse().ok()).unwrap_or(0));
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
            groups: Mutex::new(groups),
            group_sent: Mutex::new(HashMap::new()),
            group_notices: Mutex::new(notices),
            groups_shown: Mutex::new(HashMap::new()),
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
            group_receipts_set: AtomicBool::new(false),
            group_receipts_out: Mutex::new(HashSet::new()),
            clock: Instant::now(),
            known_written: Mutex::new(HashMap::new()),
            known_status: Mutex::new(HashMap::new()),
            known_app: Mutex::new(HashMap::new()),
            refused_at: Mutex::new(HashMap::new()),
            link_stats: Mutex::new(HashMap::new()),
            ble_drops: Mutex::new(HashMap::new()),
            departed: Mutex::new(VecDeque::new()),
            shown_routes: Mutex::new(HashMap::new()),
            radio_tx,
            lora: Mutex::new(LoraState::default()),
            pinned: Mutex::new(pinned),
            avatar: AtomicU16::new(avatar),
            mailbox_on: AtomicBool::new(mailbox_on),
            mail_after: AtomicU64::new(MAIL_AFTER_SECS),
            clips_in: Mutex::new(HashMap::new()),
            pings: Mutex::new(HashMap::new()),
            wanted: Mutex::new(Wanted::default()),
            carry_told: Mutex::new(HashMap::new()),
            mail_offered: Mutex::new(HashMap::new()),
            alerts: Mutex::new(alerts),
            alert_kick: Notify::new(),
            loud_alerts: AtomicBool::new(loud_alerts),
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
                            tokio::spawn(alerts_loop(task_inner.clone()));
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

    /// (copies of broadcasts and group messages, bytes of routing updates, dropped frames) sent
    /// over Wi-Fi and Bluetooth so far. For tests and measurements; the apps don't see it.
    #[doc(hidden)]
    pub fn traffic(&self) -> (u64, u64, u64) {
        let t = &self.inner.links.traffic;
        let get = |c: &std::sync::atomic::AtomicU64| c.load(Ordering::Relaxed);
        (get(&t.flood_copies), get(&t.announce_bytes), get(&t.dropped))
    }

    /// Broadcasts and group messages this device put on a LoRa mesh. For tests.
    #[doc(hidden)]
    pub fn lora_floods(&self) -> u64 {
        self.inner.links.traffic.lora_floods.load(Ordering::Relaxed)
    }

    /// Packets for one device that this one sent or passed on: direct messages, receipts,
    /// handshakes. For tests.
    #[doc(hidden)]
    pub fn direct_copies(&self) -> u64 {
        self.inner.links.traffic.direct_copies.load(Ordering::Relaxed)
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
            inner.drop_alerts_from(peer_id);
            // In a group call this device hosts, only that member's leg ends.
            let leg = inner.call.lock().ok().and_then(|c| {
                c.as_ref().and_then(|s| {
                    s.legs.iter().find(|l| l.peer_id == peer_id).map(|l| (l.session_id, s.host && s.legs.len() > 1))
                })
            });
            match leg {
                Some((sid, true)) => {
                    inner.spawn_secure(peer_id.to_string(), SecurePayload::Signal(CallSignal::End { session_id: sid }));
                    inner.end_leg(peer_id, sid, CallState::Ended, EndCause::Local);
                }
                Some((_, false)) => inner.end_call(),
                None => {}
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
        if !trusted {
            inner.drop_alerts_from(peer_id);
        }
        inner.alert_kick.notify_one();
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

    pub fn start_group_call(&self, group_id: &str, mode: CallMode) -> Result<(), TerraLinkError> {
        self.inner.start_group_call(group_id, mode)
    }

    pub fn create_group(&self, name: &str, member_ids: &[String]) -> Result<GroupInfo, TerraLinkError> {
        self.inner.create_group(name, member_ids)
    }

    pub fn list_groups(&self) -> Vec<GroupInfo> {
        self.inner.list_groups()
    }

    pub fn group_info(&self, group_id: &str) -> Option<GroupInfo> {
        self.inner.group_info_by_id(group_id)
    }

    pub fn add_group_members(&self, group_id: &str, member_ids: &[String]) -> Result<GroupInfo, TerraLinkError> {
        self.inner.add_group_members(group_id, member_ids)
    }

    pub fn remove_group_member(&self, group_id: &str, peer_id: &str) -> Result<GroupInfo, TerraLinkError> {
        self.inner.remove_group_member(group_id, peer_id)
    }

    pub fn rename_group(&self, group_id: &str, name: &str) -> Result<GroupInfo, TerraLinkError> {
        self.inner.rename_group(group_id, name)
    }

    pub fn leave_group(&self, group_id: &str) -> Result<(), TerraLinkError> {
        self.inner.leave_group(group_id)
    }

    pub fn delete_group(&self, group_id: &str) -> Result<(), TerraLinkError> {
        self.inner.delete_group(group_id)
    }

    pub fn send_group_message(&self, group_id: &str, text: &str) -> Result<String, TerraLinkError> {
        self.inner.send_group_message(group_id, text)
    }

    pub fn group_history(&self, group_id: &str, before_id: Option<&str>, limit: u32) -> Vec<ChatMessage> {
        self.inner.store.group_history(group_id, before_id, limit)
    }

    pub fn mark_group_read(&self, group_id: &str) {
        let receipts = self.inner.read_receipts.load(Ordering::Relaxed);
        if self.inner.store.mark_group_seen(group_id, receipts) && receipts {
            self.inner.group_receipts_soon();
        }
    }
}

impl Node {
    pub fn send_voice_message(&self, peer_id: &str, pcm: &[i16]) -> Result<ChatMessage, TerraLinkError> {
        self.inner.send_voice(peer_id, pcm)
    }

    pub fn send_group_voice_message(&self, group_id: &str, pcm: &[i16]) -> Result<ChatMessage, TerraLinkError> {
        self.inner.send_group_voice(group_id, pcm)
    }

    /// A voice message's clip, decoded to 16 kHz mono PCM.
    pub fn voice_clip(&self, message_id: &str) -> Result<Vec<i16>, TerraLinkError> {
        let data = self.inner.store.voice_clip(message_id).ok_or(TerraLinkError::InvalidInput)?;
        clip::decode(&data).ok_or(TerraLinkError::AudioCodecFailure)
    }

    /// Deletes one message; one still waiting to go out is cancelled with it.
    pub fn delete_message(&self, message_id: &str) -> bool {
        self.inner.forget_rtt(&[message_id.to_string()]);
        self.inner.store.delete_message(message_id)
    }

    pub fn delete_conversation(&self, peer_id: &str) {
        let ids = self.inner.store.delete_conversation(peer_id);
        self.inner.forget_rtt(&ids);
    }

    pub fn delete_group_history(&self, group_id: &str) {
        self.inner.store.delete_group_history(group_id);
    }

    pub fn delete_emergency_history(&self) {
        self.inner.store.delete_emergency_history();
    }

    /// Pings `peer_id` and waits for the answer (up to `PING_TIMEOUT` after encryption is set
    /// up). Must not be called on the core's own thread (from inside a callback).
    pub fn ping_peer(&self, peer_id: &str) -> Result<PingResult, TerraLinkError> {
        let on_core = self.control.lock().ok().and_then(|c| c.as_ref().map(|c| c.thread_id)) == Some(std::thread::current().id());
        if on_core {
            return Err(TerraLinkError::InvalidInput);
        }
        let inner = &self.inner;
        if inner.is_stopped() {
            return Err(TerraLinkError::NotRunning);
        }
        if !valid_peer_id(peer_id) || peer_id == inner.id {
            return Err(TerraLinkError::PeerNotFound);
        }
        let app = inner.routes.lock().ok().and_then(|r| r.app_of(peer_id).map(str::to_string));
        match app {
            None => return Err(TerraLinkError::PeerNotFound),
            Some(a) if !understands_v8(&a) => return Err(TerraLinkError::PeerNeedsUpdate),
            _ => {}
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let me = inner.clone();
        let peer = peer_id.to_string();
        inner.rt.spawn(async move {
            let _ = tx.send(me.ping(&peer).await);
        });
        rx.recv_timeout(SLOW_SESSION_TIMEOUT + PING_TIMEOUT + Duration::from_secs(5))
            .unwrap_or(Err(TerraLinkError::NetworkFailure))
    }

    /// Makes a trusted person's device sound. It rings only if they trust this device too, which
    /// isn't told: nothing comes back then.
    pub fn ring_peer(&self, peer_id: &str) -> Result<(), TerraLinkError> {
        let inner = &self.inner;
        if inner.is_stopped() {
            return Err(TerraLinkError::NotRunning);
        }
        if !inner.guard.is_trusted(peer_id) {
            return Err(TerraLinkError::InvalidInput);
        }
        match inner.reach(peer_id) {
            Reach::Away => return Err(TerraLinkError::PeerNotFound),
            Reach::Old => return Err(TerraLinkError::PeerNeedsAlerts),
            _ => {}
        }
        if let Ok(mut a) = inner.alerts.lock() {
            a.ring(Instant::now(), now_epoch(), random_id(), peer_id);
        }
        inner.handler.on_ring_state(peer_id.to_string(), AlertState::Waiting);
        inner.alert_kick.notify_one();
        Ok(())
    }

    pub fn stop_ring(&self, peer_id: &str) {
        let out = self.inner.alerts.lock().map(|mut a| a.stop_ring(Instant::now(), peer_id)).unwrap_or_default();
        self.inner.carry_out(out);
        self.inner.alert_kick.notify_one();
    }

    pub fn ring_state(&self, peer_id: &str) -> Option<AlertState> {
        self.inner.alerts.lock().ok()?.ring_state(peer_id)
    }

    pub fn send_sos(&self, location: Option<SharedLocation>) -> Result<(), TerraLinkError> {
        let inner = &self.inner;
        if inner.is_stopped() {
            return Err(TerraLinkError::NotRunning);
        }
        let people = inner.guard.trusted_peers();
        if people.is_empty() {
            return Err(TerraLinkError::NoTrustedPeers);
        }
        let location = location.filter(|l| crate::location::valid(l.latitude, l.longitude));
        {
            let mut a = inner.alerts.lock().map_err(|_| TerraLinkError::StorageFailure)?;
            if a.sos().is_some() {
                return Ok(()); // already going on
            }
            a.start_sos(Instant::now(), now_epoch(), random_id(), location);
        }
        inner.save_sos();
        // The message is queued like any other, so it also reaches people who are away.
        inner.tell(&people, SOS_TEXT, location);
        inner.alert_kick.notify_one();
        inner.handler.on_sos_changed();
        Ok(())
    }

    pub fn set_sos_location(&self, location: SharedLocation) {
        let inner = &self.inner;
        if !crate::location::valid(location.latitude, location.longitude) {
            return;
        }
        if inner.alerts.lock().map(|mut a| a.set_sos_location(location)).unwrap_or(false) {
            inner.save_sos();
            inner.tell(&inner.guard.trusted_peers(), "My location", Some(location));
            inner.alert_kick.notify_one();
            inner.handler.on_sos_changed();
        }
    }

    pub fn end_sos(&self) {
        let inner = &self.inner;
        if inner.alerts.lock().map(|mut a| a.end_sos(Instant::now())).unwrap_or(false) {
            inner.save_sos();
            inner.tell(&inner.guard.trusted_peers(), SAFE_TEXT, None);
            inner.alert_kick.notify_one();
            inner.handler.on_sos_changed();
        }
    }

    pub fn active_sos(&self) -> Option<ActiveSos> {
        let inner = &self.inner;
        let ((_, started_epoch, location), states) = {
            let a = inner.alerts.lock().ok()?;
            (a.sos()?, a.sos_people())
        };
        let mut people: Vec<AlertPerson> = states
            .into_iter()
            .map(|(peer_id, state)| AlertPerson { name: inner.peer_name(&peer_id), peer_id, state })
            .collect();
        people.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.peer_id.cmp(&b.peer_id)));
        Some(ActiveSos { started_epoch, location, people })
    }

    pub fn active_alerts(&self) -> Vec<LoudAlert> {
        let mut v = self.inner.alerts.lock().map(|a| a.active_incoming()).unwrap_or_default();
        for a in &mut v {
            a.name = self.inner.peer_name(&a.peer_id);
        }
        v
    }

    pub fn answer_alert(&self, peer_id: &str, id: u32, state: AlertState) {
        let out = self.inner.alerts.lock().map(|mut a| a.report(peer_id, id, state)).unwrap_or_default();
        if state == AlertState::OnMyWay && !out.is_empty() {
            let _ = self.inner.send_direct(peer_id, COMING_TEXT);
        }
        self.inner.carry_out(out);
    }

    pub fn set_loud_alerts(&self, enabled: bool) {
        self.inner.loud_alerts.store(enabled, Ordering::Relaxed);
        self.inner.store.set_setting(SETTING_LOUD_ALERTS, if enabled { "1" } else { "0" });
    }

    pub fn loud_alerts(&self) -> bool {
        self.inner.loud_alerts.load(Ordering::Relaxed)
    }

    pub fn message_info(&self, message_id: &str) -> Option<MessageInfo> {
        let r = self.inner.store.message_info(message_id)?;
        let a = &r.arrival;
        Some(MessageInfo {
            message_id: message_id.to_string(),
            is_outgoing: r.is_outgoing,
            sent_at: r.sent_at,
            received_at: r.received_at,
            delivered_at: r.delivered_at,
            read_at: r.read_at,
            hops: r.hops,
            arrival: (!r.is_outgoing && !a.link.is_empty()).then(|| arrival_label(a)),
            signal: a.rssi.filter(|_| !r.is_outgoing).map(dbm_label),
            attempts: if r.is_outgoing { r.attempts } else { 0 },
            from_mailbox: a.from_mailbox,
            mailbox_holders: r.holders,
            members: self.inner.member_receipts(message_id),
        })
    }

    /// Turning the mailbox off also drops the mail kept here for others.
    pub fn set_mailbox_enabled(&self, enabled: bool) {
        self.inner.mailbox_on.store(enabled, Ordering::Relaxed);
        self.inner.store.set_setting(SETTING_MAILBOX, if enabled { "1" } else { "0" });
        if !enabled {
            self.inner.store.clear_mailbox();
            self.inner.store.carry_only_groups(&self.inner.my_groups());
        }
    }

    /// Test hook: how long a recipient must be away before its messages go to a mailbox.
    #[doc(hidden)]
    pub fn set_mail_delay_secs(&self, secs: u64) {
        self.inner.mail_after.store(secs, Ordering::Relaxed);
    }

    pub fn mailbox_usage(&self) -> MailboxUsage {
        let (messages, recipients, bytes) = self.inner.store.mailbox_usage(now_epoch());
        MailboxUsage { enabled: self.inner.mailbox_on.load(Ordering::Relaxed), messages, recipients, bytes }
    }

    pub fn set_avatar(&self, avatar: u16) {
        let v = clean_avatar(avatar);
        self.inner.avatar.store(v, Ordering::Relaxed);
        self.inner.store.set_setting(SETTING_AVATAR, &v.to_string());
        self.inner.push_status();
    }

    pub fn avatar(&self) -> u16 {
        self.inner.avatar.load(Ordering::Relaxed)
    }
}

/// "Bluetooth via MBA-RFHN", "Wi-Fi, direct".
fn arrival_label(a: &Arrival) -> String {
    match &a.via {
        Some(v) => format!("{} via {v}", a.link),
        None => format!("{}, direct", a.link),
    }
}

fn dbm_label(rssi: i16) -> String {
    format!("{} dBm", rssi).replacen('-', "\u{2212}", 1)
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
            // Sent only to 0.8.0+ neighbours, in announces (see `send_announce_to`).
            avatar: 0,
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
        let id = info.peer_id.clone();
        if !self.guard.is_blocked(&info.peer_id) {
            self.handler.on_peer_upserted(info);
        }
        self.refresh_groups_of(&[id]);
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
            // Mail kept here for it goes at the next outbox run.
            if let Ok(mut m) = self.mail_offered.lock() {
                m.remove(&info.peer_id);
            }
        }
    }

    fn on_link_event(self: &Arc<Self>, addr: SocketAddr, event: LinkEvent) {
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
        let app = &info.app_version;
        let updated = !app.is_empty()
            && self.known_app.lock().is_ok_and(|mut m| m.insert(info.peer_id.clone(), app.clone()).as_ref() != Some(app));
        if updated {
            self.store.set_known_app(&info.peer_id, app);
        }
        let status =
            (info.battery_percent, info.battery_charging, info.sound_mode.to_wire(), info.volume_percent, info.avatar);
        if status.0 > 100 && status.2 == 0 && status.4 == 0 {
            return;
        }
        let changed = self
            .known_status
            .lock()
            .map(|mut m| m.insert(info.peer_id.clone(), status) != Some(status))
            .unwrap_or(false);
        if changed {
            self.store.set_known_status(&info.peer_id, status.0, status.1, status.2, status.3, status.4);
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
        self.tell_carried(peer_id, Instant::now());
    }

    /// `peer` left: when it is back, however soon, it is told again what is carried here.
    fn forget_told(&self, peer: &str) {
        if let Ok(mut told) = self.carry_told.lock() {
            told.remove(peer);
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
    fn on_bye(self: &Arc<Self>, peer: &str, ip: Option<IpAddr>, ble: Option<u32>) {
        let dropped = match self.routes.lock() {
            Ok(mut r) => r.drop_departed(peer, ip, ble, Instant::now()),
            Err(_) => return,
        };
        let Some((link, lost)) = dropped else { return };
        self.forget_told(peer);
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
    fn on_refused(self: &Arc<Self>, addr: SocketAddr) {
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
    fn on_ble_closed(self: &Arc<Self>, link: u32) {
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
                        RadioEvent::Frame { node, wire, rssi } => self.on_lora_frame(radio, node, &wire, rssi, now),
                    }
                }
            }
        }
    }

    fn on_lora_frame(self: &Arc<Self>, radio: u32, node: u32, wire: &[u8], rssi: i32, now: Instant) {
        let Ok(wire) = rmp_serde::from_slice::<Wire>(wire) else { return };
        if let Ok(mut r) = self.routes.lock() {
            r.touch_lora(radio, node, now);
        }
        match wire {
            // LoRa neighbours age out on their own; goodbyes aren't worth the airtime.
            // Voice never goes over LoRa.
            Wire::Bye { .. } | Wire::Voice(_) | Wire::VoiceRelay(_) => {}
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
                let rssi = (rssi != 0).then(|| rssi.clamp(-200, 50) as i16);
                self.handle_envelope_via(env, Some(peer), Some(radio), rssi);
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
            let Ok(body) = rmp_serde::to_vec(&Wire::Env(env)) else { return };
            if lora::fits(&body) || peers.is_empty() {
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
        let mut status = self.status();
        let (body, link) = {
            let Ok(mut r) = self.routes.lock() else { return };
            // LoRa neighbours share one announce per radio (see `lora_timers`).
            let Some(link) = r.direct_link(neighbor).filter(|l| l.radio().is_none()) else { return };
            let app = r.app_of(neighbor).unwrap_or_default().to_string();
            if understands_v8(&app) {
                status.avatar = self.avatar.load(Ordering::Relaxed);
            }
            let body = if understands_v12(&app) {
                let u = r.routes_for(neighbor, link, Instant::now());
                Body::Routes { seq: u.seq, reset: u.reset, changed: u.changed, gone: u.gone, status: Some(status) }
            } else {
                Body::Announce { peers: r.announce_for(neighbor), status: Some(status) }
            };
            (body, link)
        };
        let env = self.new_envelope(Some(neighbor.to_string()), 1, body);
        if let Some(frame) = transport::encode_wire(&Wire::Env(env)) {
            TrafficCounters::add(&self.links.traffic.announce_bytes, frame.len());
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

    fn visit(&self, id: &[u8], ttl: u8) -> Visit {
        let Ok(key) = <[u8; 16]>::try_from(id) else { return Visit::Repeat };
        self.seen.lock().map(|mut s| s.visit(key, ttl)).unwrap_or(Visit::Repeat)
    }

    fn originate(&self, dst: Option<String>, body: Body) {
        let env = self.new_envelope(dst, DEFAULT_TTL, body);
        self.mark_seen(&env.id);
        self.keep_flood(&env);
        self.dispatch(&env, None, None, false);
    }

    /// Sends an envelope towards its destination, or floods it. Floods go out once per LoRa
    /// radio (one broadcast reaches every TerraLink node on it), never back onto the radio
    /// they came in on, and unicasts without a route don't flood onto LoRa at all. A flood passed
    /// on for neighbour `exclude` skips those who should have it from there already, and waits
    /// its turn for LoRa when other devices put it on the same mesh. With `again`, they all had it
    /// before: whoever `exclude` sends it to itself needs no backup from here.
    fn dispatch(&self, env: &Envelope, exclude: Option<&str>, from_radio: Option<u32>, again: bool) {
        let Some(frame) = transport::encode_wire(&Wire::Env(env.clone())) else { return };
        let prio = match &env.body {
            Body::Broadcast(_) | Body::Group(_) => Priority::Mid,
            Body::Announce { .. } | Body::Routes { .. } | Body::RoutesAsk | Body::Carry(_) => Priority::Low,
            _ => Priority::High,
        };
        let now = Instant::now();
        let targets = match self.routes.lock() {
            Ok(r) => match env.dst.as_deref() {
                Some(d) => match r.next_hop(d) {
                    Some((hop, link)) if Some(hop.as_str()) != exclude => vec![link],
                    _ => r.neighbors_except(exclude).into_iter().filter(|l| l.radio().is_none()).collect(),
                },
                // Older builds close a link on a body they don't know; LoRa casts are ignored.
                None => {
                    let group = matches!(env.body, Body::Group(_));
                    r.neighbors()
                        .into_iter()
                        .filter(|(id, l)| {
                            if Some(id.as_str()) == exclude || *id == env.src {
                                return false;
                            }
                            l.radio().is_some()
                                || ((!group || r.app_of(id).is_some_and(understands_groups))
                                    && !exclude.is_some_and(|from| {
                                        if again { r.sends_itself(from, id, now) } else { r.flood_covered(&env.id, from, id, now) }
                                    }))
                        })
                        .map(|(_, l)| l)
                        .collect()
                }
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
                let turn = match (exclude, self.routes.lock()) {
                    (Some(_), Ok(r)) => r.lora_turn(&env.id, &env.src, radio, now),
                    _ => 0,
                };
                if turn > 0 && self.hold_for_lora(env, radio, &frame, now + LORA_TURN * turn as u32) {
                    continue;
                }
            }
            if matches!(env.body, Body::Broadcast(_) | Body::Group(_)) {
                let t = &self.links.traffic;
                TrafficCounters::add(if link.radio().is_some() { &t.lora_floods } else { &t.flood_copies }, 1);
            }
            if matches!(env.body, Body::Secure { .. } | Body::Handshake { .. } | Body::SessionReset) {
                TrafficCounters::add(&self.links.traffic.direct_copies, 1);
            }
            self.links.send(link, frame.clone(), prio);
        }
    }

    /// Keeps a flood back from `radio` until `due`: another device puts it on the same mesh first.
    /// False when too many wait already (it then goes out at once).
    fn hold_for_lora(&self, env: &Envelope, radio: u32, frame: &transport::Frame, due: Instant) -> bool {
        let Ok(mut l) = self.lora.lock() else { return false };
        if l.held.len() >= MAX_LORA_HELD {
            return false;
        }
        l.held.push(HeldFlood { id: env.id.clone(), radio, due, frame: frame.clone() });
        true
    }

    /// Sends the floods whose turn came without hearing them on the radio.
    fn send_held(&self, now: Instant) {
        let due: Vec<HeldFlood> = match self.lora.lock() {
            Ok(mut l) if l.held.iter().any(|h| h.due <= now) => {
                let (due, wait) = std::mem::take(&mut l.held).into_iter().partition(|h| h.due <= now);
                l.held = wait;
                due
            }
            _ => return,
        };
        for h in due {
            TrafficCounters::add(&self.links.traffic.lora_floods, 1);
            self.links.send(LinkTarget::LoraCast(h.radio), h.frame, Priority::Mid);
        }
    }

    fn handle_envelope(self: &Arc<Self>, env: Envelope, from: Option<String>) {
        self.handle_envelope_via(env, from, None, None);
    }

    /// How an envelope from neighbour `from` came in, for the message info view.
    fn arrival(&self, from: Option<&str>, radio: Option<u32>, lora_rssi: Option<i16>, relayed: bool) -> Arrival {
        let Ok(r) = self.routes.lock() else { return Arrival::default() };
        let info = from.and_then(|f| r.info(f));
        let link = match (radio, from.and_then(|f| r.direct_link(f))) {
            (Some(_), _) | (None, Some(LinkTarget::Lora { .. } | LinkTarget::LoraCast(_))) => "LoRa",
            (None, Some(LinkTarget::Ble(_))) => "Bluetooth",
            (None, Some(LinkTarget::Tcp(_))) => "Wi-Fi",
            (None, None) => "",
        };
        let rssi = match radio {
            Some(_) => lora_rssi,
            None if link == "Bluetooth" => info.as_ref().map(|i| i.rssi_dbm).filter(|&v| v > -127),
            None => None,
        };
        Arrival {
            link: link.to_string(),
            via: if relayed { info.map(|i| i.display_name) } else { None },
            rssi,
            from_mailbox: false,
        }
    }

    /// `handle_envelope` for an envelope that arrived on LoRa radio `radio` (with its signal).
    fn handle_envelope_via(self: &Arc<Self>, mut env: Envelope, from: Option<String>, radio: Option<u32>, lora_rssi: Option<i16>) {
        // Routing updates are the neighbour's own, for us alone. They come every few seconds, so
        // they stay out of the repeat memory.
        if env.body.stays_on_link() {
            if from.as_deref() == Some(env.src.as_str())
                && env.dst.as_ref().is_none_or(|d| *d == self.id)
                && !self.guard.is_blocked(&env.src)
            {
                self.deliver(env, &Arrival::default());
            }
            return;
        }
        // No message travels further than one sent here, whatever it claims.
        env.ttl = env.ttl.min(DEFAULT_TTL);
        // Someone else put this on the radio's mesh: no need to repeat it there.
        if let (Some(radio), Ok(mut l)) = (radio, self.lora.lock()) {
            l.held.retain(|h| h.radio != radio || h.id != env.id);
        }
        // Only floods take every way there is; the rest follow one route.
        let visit = self.visit(&env.id, if env.dst.is_none() { env.ttl } else { u8::MAX });
        if visit == Visit::Repeat || env.src == self.id || !valid_peer_id(&env.src) {
            return;
        }
        if visit == Visit::Further {
            self.forward_further(env, from, radio);
            return;
        }
        let now = self.now_ms();
        // Limits are keyed by (link, source): a forged `src` can only exhaust its own link's budget.
        let key = format!("{}|{}", from.as_deref().unwrap_or(""), env.src);
        let blocked = self.guard.is_blocked(&env.src);
        if let Body::Broadcast(b) = &env.body {
            // Only correctly signed broadcasts are delivered or relayed; replays under a new
            // envelope id are dropped by message id; floods are capped per source.
            let refused = env.dst.is_some()
                || !signed_by(&env.src, b)
                || Uuid::parse_str(&b.message_id).is_ok_and(|u| !self.mark_seen(u.as_bytes()))
                || (!self.guard.is_trusted(&env.src) && !self.guard.allow_broadcast(&key, now));
            if refused {
                // A copy with more hops left doesn't get past this either.
                self.mark_seen(&env.id);
                return;
            }
        }
        // Group messages are floods too: relayed by everyone (on 0.7.0+), read only by members.
        if let Body::Group(_) = &env.body {
            if env.dst.is_some() || !self.guard.allow_group(&key, &env.src, now) {
                self.mark_seen(&env.id);
                return;
            }
        }
        match env.dst.as_deref() {
            // Personal block: nothing from a blocked peer reaches this user.
            Some(d) if d == self.id => {
                if !blocked {
                    let arr = self.arrival(from.as_deref(), radio, lora_rssi, env.hops > 0);
                    self.deliver(env, &arr);
                }
            }
            Some(_) => {
                if self.guard.allow_relay(&key, now) {
                    self.forward(env, from, radio, false);
                }
            }
            None => {
                // Someone may have carried it here already; it still goes on to the others.
                if self.flood_is_new(&env) {
                    if !blocked {
                        let arr = self.arrival(from.as_deref(), radio, lora_rssi, env.hops > 0);
                        self.deliver(env.clone(), &arr);
                    }
                    self.keep_flood(&env);
                }
                self.forward(env, from, radio, false);
            }
        }
    }

    /// Passes on a flood this device has had already, from a copy that can travel further. The
    /// first copy to come may have made a detour, and would run out of hops before the far end.
    fn forward_further(&self, env: Envelope, from: Option<String>, radio: Option<u32>) {
        let real = env.dst.is_none()
            && match &env.body {
                Body::Broadcast(b) => signed_by(&env.src, b),
                Body::Group(_) => true,
                _ => false,
            };
        if !real {
            return;
        }
        // It takes the place of the earlier copy that still waits for its turn on LoRa.
        if let Ok(mut l) = self.lora.lock() {
            l.held.retain(|h| h.id != env.id);
        }
        self.forward(env, from, radio, true);
    }

    fn forward(&self, mut env: Envelope, from: Option<String>, from_radio: Option<u32>, again: bool) {
        if env.ttl <= 1 {
            return;
        }
        env.ttl -= 1;
        env.hops = env.hops.saturating_add(1);
        self.dispatch(&env, from.as_deref(), from_radio, again);
    }

    fn deliver(self: &Arc<Self>, env: Envelope, arr: &Arrival) {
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
                        self.on_secure(src, hops, p, arr);
                    }
                }
                Err(DecryptError::Replay) => {}
                Err(_) => self.originate(Some(src), Body::SessionReset),
            },
            Body::SessionReset => {
                self.crypto.drop_session(&src);
                self.store.group_owed_again(&src);
                self.outbox_kick.notify_one();
            }
            Body::Broadcast(b) => self.on_broadcast(src, hops, b, arr),
            Body::Group(g) => {
                self.on_group_envelope(&src, hops, &g, arr);
            }
            Body::Carry(op) => self.on_carry(src, op),
            Body::Announce { peers, status } => {
                let changed = match self.routes.lock() {
                    Ok(mut r) => r.apply_announce(&src, &peers, status.as_ref(), Instant::now()),
                    Err(_) => return,
                };
                self.routes_changed(changed);
            }
            Body::Routes { seq, reset, changed, gone, status } => {
                let update = RoutesUpdate { seq, reset, changed, gone };
                let applied = match self.routes.lock() {
                    Ok(mut r) => r.apply_routes(&src, &update, status.as_ref(), Instant::now()),
                    Err(_) => return,
                };
                match applied {
                    Some(changed) => self.routes_changed(changed),
                    None => self.ask_routes(&src),
                }
            }
            Body::RoutesAsk => {
                let now = self.routes.lock().map(|mut r| r.forget_sent(&src, Instant::now())).unwrap_or(false);
                if now {
                    self.send_announce_to(&src);
                }
            }
        }
    }

    fn routes_changed(&self, changed: Vec<PeerInfo>) {
        let any = !changed.is_empty();
        for info in changed {
            self.emit_peer(info);
        }
        if any {
            self.outbox_kick.notify_one();
        }
    }

    /// Asks a neighbour for its whole list after one of its updates went missing.
    fn ask_routes(&self, neighbor: &str) {
        self.send_on_link(neighbor, Body::RoutesAsk);
    }

    /// Sends something meant for a Wi-Fi or Bluetooth neighbour alone.
    fn send_on_link(&self, neighbor: &str, body: Body) {
        let link = self.routes.lock().ok().and_then(|r| r.direct_link(neighbor)).filter(|l| l.radio().is_none());
        let env = self.new_envelope(Some(neighbor.to_string()), 1, body);
        if let (Some(link), Some(frame)) = (link, transport::encode_wire(&Wire::Env(env))) {
            self.links.send(link, frame, Priority::Low);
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
            group_id: None,
            voice: None,
            receipts: None,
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
            group_id: None,
            voice: None,
            receipts: None,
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

    fn on_broadcast(&self, src: String, hops: u8, b: BroadcastMsg, arr: &Arrival) {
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
            group_id: None,
            voice: None,
            receipts: None,
        };
        if self.store.insert_arrived(&msg, Some(arr)).unwrap_or(false) {
            self.handler.on_message_received(msg);
        }
    }

    fn on_secure(self: &Arc<Self>, src: String, hops: u8, payload: SecurePayload, arr: &Arrival) {
        match payload {
            SecurePayload::Chat {
                message_id,
                sender_name,
                text,
                ts,
            } => {
                let chat = BatchedChat { message_id, sender_name, text, ts };
                if self.accept_chat(&src, hops, &chat, arr) {
                    self.spawn_secure(src, SecurePayload::Ack { message_id: chat.message_id });
                }
            }
            SecurePayload::Batch { chats } => {
                let message_ids: Vec<String> = chats
                    .into_iter()
                    .take(MAX_BATCH)
                    .filter(|c| self.accept_chat(&src, hops, c, arr))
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
                    } else {
                        self.on_group_receipt(&src, id, true);
                    }
                }
            }
            SecurePayload::Signal(sig) => self.on_call_signal(src, sig),
            SecurePayload::Group(g) => self.on_group_control(src, g),
            SecurePayload::ClipPart(cp) => {
                if let Some(id) = self.on_clip_part(&src, hops, cp, None, arr) {
                    self.spawn_secure(src, SecurePayload::Ack { message_id: id });
                }
            }
            SecurePayload::Mail(op) => self.on_mail(src, hops, op, arr),
            SecurePayload::Ping { nonce } => {
                if self.guard.allow_ping(&src, self.now_ms()) {
                    self.spawn_secure(src, SecurePayload::Pong { nonce, hops });
                }
            }
            SecurePayload::Alert(op) => self.on_alert_op(&src, op),
            SecurePayload::Pong { nonce, hops: there } => {
                let waiting = self.pings.lock().ok().and_then(|mut p| p.remove(&nonce));
                if let Some((peer, tx)) = waiting {
                    if peer == src {
                        let _ = tx.send((there, hops, arr.clone()));
                    }
                }
            }
        }
    }

    /// Stores an incoming direct message. True when it should be acknowledged: always for a valid
    /// message, even one already stored, since the previous receipt may have been lost.
    fn accept_chat(&self, src: &str, hops: u8, chat: &BatchedChat, arr: &Arrival) -> bool {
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
            group_id: None,
            voice: None,
            receipts: None,
        };
        if self.store.insert_arrived(&msg, Some(arr)).unwrap_or(false) {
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
        } else {
            self.on_group_receipt(src, message_id, false);
        }
    }

    // ---------------------------------------------------------------------
    // Receipts for group messages (1.3.0)
    // ---------------------------------------------------------------------

    /// A member has, or read, an own group message. Receipts for anything else change nothing.
    fn on_group_receipt(&self, src: &str, message_id: String, read: bool) {
        if let Some(r) = self.store.group_receipt(&message_id, src, read, now_epoch()) {
            self.handler.on_group_receipts(message_id, r);
        }
    }

    fn owe_group_receipt(self: &Arc<Self>, sender: &str, message_id: &str) {
        self.store.owe_group_ack(sender, message_id, now_epoch());
        self.group_receipts_soon();
    }

    /// Senders that can take the group receipts waiting for them now: in reach without crossing
    /// LoRa, and on 1.3.0 or later. The others stay waiting.
    fn group_receipts_due(&self) -> Vec<String> {
        let mut peers = self.store.group_owed_peers(now_epoch());
        peers.retain(|p| {
            // Someone this user blocked learns nothing from it.
            let blocked = self.guard.is_blocked(p);
            if blocked {
                self.store.group_owed_drop(p);
            }
            !blocked
        });
        if peers.is_empty() {
            return peers;
        }
        let Ok(r) = self.routes.lock() else { return Vec::new() };
        let Ok(busy) = self.group_receipts_out.lock() else { return Vec::new() };
        peers.retain(|p| !busy.contains(p) && !r.is_slow(p) && r.app_of(p).is_some_and(understands_v13));
        peers
    }

    /// Sends the waiting group receipts after a random pause: a whole group has each message at
    /// the same moment, and a receipt sent a little later can speak for several.
    fn group_receipts_soon(self: &Arc<Self>) {
        if self.is_stopped() || self.group_receipts_due().is_empty() || self.group_receipts_set.swap(true, Ordering::AcqRel) {
            return;
        }
        let spread = (GROUP_RECEIPTS_LATEST - GROUP_RECEIPTS_EARLIEST).as_millis() as u64;
        let pause = GROUP_RECEIPTS_EARLIEST + Duration::from_millis(u64::from_le_bytes(random_bytes::<8>()) % spread);
        let me = self.clone();
        self.rt.spawn(async move {
            tokio::time::sleep(pause).await;
            me.group_receipts_set.store(false, Ordering::Release);
            for peer in me.group_receipts_due() {
                if me.group_receipts_out.lock().is_ok_and(|mut out| out.insert(peer.clone())) {
                    let me = me.clone();
                    tokio::spawn(async move {
                        let sent = me.send_group_receipts(&peer).await;
                        if let Ok(mut out) = me.group_receipts_out.lock() {
                            out.remove(&peer);
                        }
                        if sent {
                            me.group_receipts_soon(); // what came in meanwhile, or didn't fit
                        }
                    });
                }
            }
        });
    }

    /// One packet of each kind at most. False when the peer couldn't be reached.
    async fn send_group_receipts(self: &Arc<Self>, peer: &str) -> bool {
        for read in [true, false] {
            let message_ids = self.store.group_owed(peer, read, if read { MAX_RECEIPTS } else { MAX_BATCH as u32 });
            if message_ids.is_empty() {
                continue;
            }
            let ids = message_ids.clone();
            let payload = if read { SecurePayload::Read { message_ids } } else { SecurePayload::Acks { message_ids } };
            if self.send_secure(peer, &payload).await.is_err() {
                return false;
            }
            self.store.group_owed_sent(peer, read, &ids, now_epoch());
        }
        true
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
        self.send_owed_acks();
        self.group_receipts_soon();
        for to in self.store.mail_recipients(now_epoch()) {
            self.offer_mail(&to, false);
        }
        let now = now_epoch();
        // Due messages per recipient, oldest first.
        let mut due: Vec<(String, Vec<OutboxItem>)> = Vec::new();
        for item in self.store.outbox(64) {
            // A message held in a mailbox waits as long as the mail does.
            let expired = if item.held {
                now.saturating_sub(item.queued_at) > MAIL_EXPIRY_SECS
            } else {
                now.saturating_sub(item.queued_at) > MESSAGE_EXPIRY_SECS || item.attempts >= MAX_ATTEMPTS
            };
            if expired {
                if self.store.set_status(&item.message_id, DeliveryStatus::Failed, None) {
                    self.handler
                        .on_message_status(item.message_id.clone(), DeliveryStatus::Failed);
                }
                continue;
            }
            if self.guard.is_blocked(&item.recipient_id) {
                continue; // paused while blocked
            }
            let (reachable, slow, app) = self
                .routes
                .lock()
                .map(|r| {
                    (
                        r.contains(&item.recipient_id),
                        r.is_slow(&item.recipient_id),
                        r.app_of(&item.recipient_id).map(str::to_string),
                    )
                })
                .unwrap_or((false, false, None));
            if !reachable {
                // Store-and-forward: wait until a route appears, and meanwhile leave it with
                // devices that can hand it over.
                self.maybe_deposit(&item, now);
                continue;
            }
            if item.voice {
                if app.is_some_and(|a| !understands_v8(&a)) {
                    if self.store.set_status(&item.message_id, DeliveryStatus::Failed, None) {
                        self.handler.on_message_status(item.message_id.clone(), DeliveryStatus::Failed);
                    }
                    continue;
                }
                if slow {
                    continue; // voice waits for a Wi-Fi or Bluetooth route
                }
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
            let (voice, items): (Vec<OutboxItem>, Vec<OutboxItem>) = items.into_iter().partition(|i| i.voice);
            for item in voice {
                self.send_clip(peer.clone(), item);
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
            me.sent(&peer, ids);
        });
    }

    /// Messages to `peer` went out: wait for their receipts.
    fn sent(&self, peer: &str, ids: Vec<String>) {
        {
            let me = self;
            for id in ids {
                if let Ok(mut p) = me.pending_rtt.lock() {
                    if p.len() >= MAX_PENDING_RTT {
                        p.retain(|_, (_, at)| at.elapsed() < RTT_SAMPLE_MAX);
                    }
                    if p.len() < MAX_PENDING_RTT {
                        p.insert(id.clone(), (peer.to_string(), Instant::now()));
                    }
                }
                if me.store.set_status(&id, DeliveryStatus::Sent, None) {
                    me.handler.on_message_status(id, DeliveryStatus::Sent);
                }
            }
        }
    }

    fn forget_rtt(&self, ids: &[String]) {
        if let Ok(mut p) = self.pending_rtt.lock() {
            for id in ids {
                p.remove(id);
            }
        }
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

        // Ring timeout, per leg: a group call's host stops ringing members that don't answer.
        let expired: Vec<(String, u32)> = self
            .call
            .lock()
            .ok()
            .and_then(|c| {
                c.as_ref().map(|s| {
                    s.legs
                        .iter()
                        .filter(|l| l.phase != Phase::Connected && l.created.elapsed() > RING_TIMEOUT)
                        .map(|l| (l.peer_id.clone(), l.session_id))
                        .collect()
                })
            })
            .unwrap_or_default();
        for (peer, sid) in expired {
            self.spawn_secure(peer.clone(), SecurePayload::Signal(CallSignal::End { session_id: sid }));
            self.end_leg(&peer, sid, CallState::Ended, EndCause::Timeout);
        }
        self.group_tick();
        self.refresh_groups_of(&[]);
        self.mail_tick();
        self.carry_tick();
    }

    fn peers_lost(self: &Arc<Self>, lost: Vec<String>, why: Gone) {
        if lost.is_empty() {
            return;
        }
        self.refresh_groups_of(&lost);
        // A connected call outlives a closed Bluetooth link: IP often takes over (the side that
        // learns the address first closes the link), so the lost-path timer in voice_tx_loop
        // decides whether the call is really gone.
        let legs: Vec<(String, u32)> = self
            .call
            .lock()
            .ok()
            .and_then(|c| {
                c.as_ref().map(|s| {
                    s.legs
                        .iter()
                        .filter(|l| !(matches!(why, Gone::BluetoothClosed) && l.phase == Phase::Connected))
                        .map(|l| (l.peer_id.clone(), l.session_id))
                        .collect()
                })
            })
            .unwrap_or_default();
        let now = now_epoch();
        for id in lost {
            self.forget_told(&id);
            for (_, sid) in legs.iter().filter(|(p, _)| *p == id) {
                self.end_leg(&id, *sid, CallState::Ended, EndCause::Lost);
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
    // Voice messages (0.8.0)
    // ---------------------------------------------------------------------

    fn send_voice(self: &Arc<Self>, peer_id: &str, pcm: &[i16]) -> Result<ChatMessage, TerraLinkError> {
        if self.is_stopped() {
            return Err(TerraLinkError::NotRunning);
        }
        if !valid_peer_id(peer_id) || peer_id == self.id {
            return Err(TerraLinkError::PeerNotFound);
        }
        let (slow, app) = self
            .routes
            .lock()
            .map(|r| (r.is_slow(peer_id), r.app_of(peer_id).map(str::to_string)))
            .unwrap_or((false, None));
        if slow {
            return Err(TerraLinkError::VoiceNeedsWifi);
        }
        if app.is_some_and(|a| !understands_v8(&a)) {
            return Err(TerraLinkError::PeerNeedsUpdate);
        }
        let c = clip::encode(pcm).ok_or(TerraLinkError::InvalidInput)?;
        let msg = ChatMessage {
            message_id: Uuid::new_v4().to_string(),
            sender_id: self.id.clone(),
            sender_name: self.name(),
            recipient_id: Some(peer_id.to_string()),
            text: String::new(),
            timestamp_epoch: now_epoch(),
            hops: 0,
            is_outgoing: true,
            status: DeliveryStatus::Pending,
            call: None,
            is_request: false,
            group_id: None,
            voice: Some(VoiceInfo { duration_ms: c.duration_ms, waveform: c.waveform }),
            receipts: None,
        };
        self.store.insert_with_clip(&msg, None, Some(&c.data))?;
        self.handler.on_message_received(msg.clone());
        self.outbox_kick.notify_one();
        Ok(msg)
    }

    /// The parts of a stored voice message, ready to send.
    fn clip_parts(&self, message_id: &str, sender_name: &str, ts: u64) -> Option<Vec<ClipPart>> {
        let data = self.store.voice_clip(message_id)?;
        let voice = self.store.message(message_id)?.voice?;
        let chunks = clip::parts(&data);
        let n = chunks.len() as u8;
        Some(
            chunks
                .into_iter()
                .enumerate()
                .map(|(i, d)| ClipPart {
                    message_id: message_id.to_string(),
                    part: i as u8,
                    parts: n,
                    ts,
                    sender_name: sender_name.to_string(),
                    duration_ms: voice.duration_ms,
                    waveform: if i == 0 { voice.waveform.clone() } else { Vec::new() },
                    data: d.to_vec(),
                })
                .collect(),
        )
    }

    /// Sends a queued voice message to `peer`, part by part.
    fn send_clip(self: &Arc<Self>, peer: String, item: OutboxItem) {
        let me = self.clone();
        self.rt.spawn(async move {
            let Some(parts) = me.clip_parts(&item.message_id, &item.sender_name, item.timestamp) else { return };
            for p in parts {
                if me.send_secure(&peer, &SecurePayload::ClipPart(p)).await.is_err() {
                    return;
                }
            }
            me.sent(&peer, vec![item.message_id]);
        });
    }

    fn send_group_voice(self: &Arc<Self>, group_id: &str, pcm: &[i16]) -> Result<ChatMessage, TerraLinkError> {
        if self.is_stopped() {
            return Err(TerraLinkError::NotRunning);
        }
        let (key, epoch, members) = {
            let gs = self.groups.lock().map_err(|_| TerraLinkError::NetworkFailure)?;
            let g = gs.get(group_id).filter(|g| !g.left && g.is_member(&self.id)).ok_or(TerraLinkError::GroupNotFound)?;
            let members: Vec<String> = g.members.iter().map(|m| m.id.clone()).filter(|m| *m != self.id).collect();
            (g.key, g.epoch, members)
        };
        let c = clip::encode(pcm).ok_or(TerraLinkError::InvalidInput)?;
        let message_id = Uuid::new_v4().to_string();
        let ts = now_epoch();
        let name = self.name();
        let chunks = clip::parts(&c.data);
        let n = chunks.len() as u8;
        let mut envelopes = Vec::with_capacity(chunks.len());
        for (i, d) in chunks.into_iter().enumerate() {
            let cp = ClipPart {
                message_id: message_id.clone(),
                part: i as u8,
                parts: n,
                ts,
                sender_name: name.clone(),
                duration_ms: c.duration_ms,
                waveform: if i == 0 { c.waveform.clone() } else { Vec::new() },
                data: d.to_vec(),
            };
            let text = clip_digest(&cp);
            let sig = self.crypto.identity.sign(&group_signing_input(group_id, &message_id, &name, &text, ts));
            let plain = GroupMsg {
                message_id: message_id.clone(),
                sender_name: name.clone(),
                text,
                ts,
                ed_pub: self.crypto.identity.ed_public.to_vec(),
                sig: sig.to_vec(),
                clip: Some(cp),
            };
            let bytes = rmp_serde::to_vec(&plain).map_err(|_| TerraLinkError::InvalidInput)?;
            let (nonce, sealed) =
                group_seal(&key, epoch, group_id, &self.id, &bytes).ok_or(TerraLinkError::NetworkFailure)?;
            envelopes.push(GroupEnvelope { group_id: group_id.to_string(), epoch, nonce, sealed });
        }
        let msg = ChatMessage {
            message_id,
            sender_id: self.id.clone(),
            sender_name: name,
            recipient_id: None,
            text: String::new(),
            timestamp_epoch: ts,
            hops: 0,
            is_outgoing: true,
            status: DeliveryStatus::Sent,
            call: None,
            is_request: false,
            group_id: Some(group_id.to_string()),
            voice: Some(VoiceInfo { duration_ms: c.duration_ms, waveform: c.waveform }),
            receipts: no_receipts_yet(&members),
        };
        self.store.insert_for_group(&msg, Some(&c.data), &members)?;
        for env in envelopes {
            self.originate(None, Body::Group(env));
        }
        self.handler.on_message_received(msg.clone());
        Ok(msg)
    }

    /// One part of a voice message from `src` (in a group when `group` is set). When the last
    /// part is in, the message is stored and shown. Returns its id when it should be
    /// acknowledged: it is complete now, or was already (and this is its last part again).
    fn on_clip_part(&self, src: &str, hops: u8, cp: ClipPart, group: Option<String>, arr: &Arrival) -> Option<String> {
        let parts = usize::from(cp.parts);
        if parts == 0
            || parts > MAX_CLIP_PARTS
            || usize::from(cp.part) >= parts
            || cp.data.is_empty()
            || cp.data.len() > CLIP_PART_BYTES
            || Uuid::parse_str(&cp.message_id).is_err()
        {
            return None;
        }
        if self.store.message_exists(&cp.message_id) {
            return (usize::from(cp.part) + 1 == parts).then_some(cp.message_id);
        }
        let key = format!("{src}|{}", cp.message_id);
        let done = {
            let mut map = self.clips_in.lock().ok()?;
            map.retain(|_, p| p.created.elapsed() < CLIP_PARTIAL_TTL);
            if !map.contains_key(&key) {
                let (count, bytes) = map
                    .values()
                    .filter(|p| p.sender == src)
                    .fold((0, 0), |(n, b), p| (n + 1, b + p.bytes));
                if count >= MAX_PARTIAL_CLIPS || bytes + cp.data.len() > MAX_PARTIAL_BYTES {
                    return None;
                }
                map.insert(
                    key.clone(),
                    PartialClip {
                        sender: src.to_string(),
                        group_id: group.clone(),
                        parts: vec![None; parts],
                        meta: None,
                        hops,
                        arrival: arr.clone(),
                        created: Instant::now(),
                        bytes: 0,
                    },
                );
            }
            let p = map.get_mut(&key)?;
            if p.parts.len() != parts || p.group_id != group {
                return None;
            }
            let i = usize::from(cp.part);
            if i == 0 {
                p.meta = Some((cp.ts, cp.sender_name, cp.waveform));
            }
            if p.parts[i].is_none() {
                p.bytes += cp.data.len();
                p.parts[i] = Some(cp.data);
            }
            if p.bytes > MAX_PARTIAL_BYTES {
                map.remove(&key);
                return None;
            }
            if p.meta.is_none() || p.parts.iter().any(Option::is_none) {
                return None;
            }
            map.remove(&key)?
        };
        let (ts, sender_name, waveform) = done.meta?;
        let data: Vec<u8> = done.parts.into_iter().flatten().flatten().collect();
        let duration_ms = clip::duration_ms(&data)?;
        // Counted like a text message once it is all here (groups are limited per envelope).
        if group.is_none() && self.guard.allow_message(src, self.now_ms()) != Verdict::Allow {
            return None;
        }
        let request = group.is_none() && self.guard.trusted_only() && !self.guard.is_trusted(src);
        let msg = ChatMessage {
            message_id: cp.message_id,
            sender_id: src.to_string(),
            sender_name: clean_name(&sender_name),
            recipient_id: group.is_none().then(|| self.id.clone()),
            text: String::new(),
            timestamp_epoch: ts,
            hops: done.hops,
            is_outgoing: false,
            status: DeliveryStatus::Delivered,
            call: None,
            is_request: request,
            group_id: group,
            voice: Some(VoiceInfo {
                duration_ms,
                waveform: if waveform.len() == WAVEFORM_BARS { waveform } else { vec![0; WAVEFORM_BARS] },
            }),
            receipts: None,
        };
        let id = msg.message_id.clone();
        if self.store.insert_with_clip(&msg, Some(&done.arrival), Some(&data)).unwrap_or(false) {
            if request {
                self.store.mark_request(src, &msg.sender_name, now_epoch());
            }
            self.handler.on_message_received(msg);
        }
        Some(id)
    }

    // ---------------------------------------------------------------------
    // Carried broadcasts and group messages (1.2.0, see carry.rs)
    // ---------------------------------------------------------------------

    /// Groups this device is in.
    fn my_groups(&self) -> Vec<String> {
        self.groups.lock().map(|gs| gs.values().filter(|g| !g.left).map(|g| g.id.clone()).collect()).unwrap_or_default()
    }

    fn flood_is_new(&self, env: &Envelope) -> bool {
        carry_id(env).is_none_or(|id| !self.store.carry_unknown(&[id]).is_empty())
    }

    /// Keeps a broadcast or group message sent or heard here, for devices that missed it.
    fn keep_flood(&self, env: &Envelope) {
        let Some(id) = carry_id(env) else { return };
        let (keep, group) = match &env.body {
            Body::Broadcast(_) => (carry::KEEP_BROADCAST_SECS, None),
            Body::Group(g) => (carry::KEEP_GROUP_SECS, Some(g)),
            _ => return,
        };
        let delivered = group.is_none_or(|g| env.src == self.id || self.can_open(&env.src, g));
        if let Ok(body) = rmp_serde::to_vec(&env.body) {
            self.keep_carried(id, &env.src, group.map(|g| g.group_id.clone()), body, keep, delivered);
        }
        if let Ok(mut w) = self.wanted.lock() {
            w.got(&id);
        }
    }

    /// Whether this device is in the group and has the message's key. If not, the key (or the
    /// whole group) may still be on its way: see `open_carried`.
    fn can_open(&self, src: &str, g: &GroupEnvelope) -> bool {
        let now = now_epoch();
        let Ok(gs) = self.groups.lock() else { return false };
        gs.get(&g.group_id).is_some_and(|x| {
            !x.left
                && x.is_member(src)
                && (x.key_for(g.epoch, now).is_some() || self.store.old_group_key(&g.group_id, g.epoch, now).is_some())
        })
    }

    /// Stores a message to carry. Messages of other people's groups are kept only while
    /// *Hold messages for others* is on, and only text; what isn't kept is remembered.
    fn keep_carried(&self, id: carry::Id, src: &str, group_id: Option<String>, body: Vec<u8>, left: u64, delivered: bool) {
        let mine = group_id.as_ref().is_none_or(|g| self.my_groups().contains(g));
        let max = if mine { carry::ITEM_BYTES } else { carry::STRANGER_ITEM_BYTES };
        let keep = body.len() <= max && (mine || self.mailbox_on.load(Ordering::Relaxed));
        let now = now_epoch();
        let row = CarriedRow { id, src: src.to_string(), group_id, body: keep.then_some(body), expires: now + left, delivered };
        self.store.carry_keep(&row, now);
    }

    /// A 1.2.0+ neighbour over Wi-Fi or Bluetooth.
    fn takes_carried(&self, peer: &str) -> bool {
        self.routes.lock().is_ok_and(|r| {
            r.direct_link(peer).is_some_and(|l| l.radio().is_none()) && r.app_of(peer).is_some_and(understands_v12)
        })
    }

    /// Tells a neighbour what is carried here: when it appears, and now and then.
    fn tell_carried(&self, peer: &str, now: Instant) {
        if !self.takes_carried(peer) {
            return;
        }
        let met = {
            let Ok(mut told) = self.carry_told.lock() else { return };
            if told.get(peer).is_some_and(|t| now.saturating_duration_since(*t) < carry::HAVE_EVERY) {
                return;
            }
            told.insert(peer.to_string(), now).is_none()
        };
        self.send_carried_list(peer, met);
    }

    fn send_carried_list(&self, peer: &str, met: bool) {
        let ids = self.store.carry_list(now_epoch());
        if met || !ids.is_empty() {
            self.send_on_link(peer, Body::Carry(CarryOp::Have { met, ids: carry::join_ids(&ids) }));
        }
    }

    fn carry_tick(&self) {
        let now = Instant::now();
        let near: Vec<String> =
            self.routes.lock().map(|r| r.neighbors().into_iter().map(|(id, _)| id).collect()).unwrap_or_default();
        // One that left and comes back is told again.
        if let Ok(mut told) = self.carry_told.lock() {
            told.retain(|id, _| near.contains(id));
        }
        for n in &near {
            self.tell_carried(n, now);
        }
        let others = self.wanted.lock().map(|mut w| w.timed_out(now)).unwrap_or_default();
        for o in others {
            self.ask_carried(&o);
        }
    }

    /// Asks `peer` for the next items it has and this device misses.
    fn ask_carried(&self, peer: &str) {
        let ids = self.wanted.lock().map(|mut w| w.ask(peer, Instant::now())).unwrap_or_default();
        if !ids.is_empty() {
            self.send_on_link(peer, Body::Carry(CarryOp::Want { ids: carry::join_ids(&ids) }));
        }
    }

    fn on_carry(self: &Arc<Self>, from: String, op: CarryOp) {
        match op {
            CarryOp::Have { met, ids } => {
                let now = Instant::now();
                let tell = met
                    && self.takes_carried(&from)
                    && self.carry_told.lock().is_ok_and(|mut told| {
                        let due = told.get(&from).is_none_or(|t| now.saturating_duration_since(*t) >= carry::HAVE_GAP);
                        if due {
                            told.insert(from.clone(), now);
                        }
                        due
                    });
                if tell {
                    self.send_carried_list(&from, false);
                }
                let missing = self.store.carry_unknown(&carry::split_ids(&ids));
                if let Ok(mut w) = self.wanted.lock() {
                    w.offered(&from, &missing);
                }
                self.ask_carried(&from);
            }
            CarryOp::Want { ids } => {
                let now = now_epoch();
                let items = self
                    .store
                    .carry_get(&carry::split_ids(&ids), carry::REPLY_BYTES, now)
                    .into_iter()
                    .map(|r| CarriedItem {
                        id: r.id.to_vec(),
                        src: r.src,
                        left: r.expires.saturating_sub(now) as u32,
                        body: r.body.unwrap_or_default(),
                    })
                    .collect();
                self.send_on_link(&from, Body::Carry(CarryOp::Items { items }));
            }
            CarryOp::Items { items } => {
                let (mut good, mut bad) = (Vec::new(), Vec::new());
                for item in items {
                    let Ok(id) = carry::Id::try_from(item.id.as_slice()) else { continue };
                    // Only what was asked for.
                    if !self.wanted.lock().is_ok_and(|w| w.is_asked(&id, &from)) {
                        continue;
                    }
                    if self.take_carried(&from, id, item) {
                        good.push(id);
                    } else {
                        bad.push(id);
                    }
                }
                if let Ok(mut w) = self.wanted.lock() {
                    w.answered(&from, &good, &bad);
                }
                self.pass_on_carried(&from, &good);
                self.ask_carried(&from);
            }
        }
    }

    /// Takes in a message `from` carried here. False when it isn't what it claims to be.
    fn take_carried(self: &Arc<Self>, from: &str, id: carry::Id, item: CarriedItem) -> bool {
        if item.body.len() > carry::ITEM_BYTES || !valid_peer_id(&item.src) {
            return false;
        }
        let Ok(body) = rmp_serde::from_slice::<Body>(&item.body) else { return false };
        let quiet = self.guard.is_blocked(&item.src) || item.src == self.id;
        let relayed = item.src != from;
        let arr = Arrival { from_mailbox: true, ..self.arrival(Some(from), None, None, relayed) };
        let hops = if relayed { 2 } else { 1 };
        let left = u64::from(item.left);
        match body {
            Body::Broadcast(b) => {
                let real = Uuid::parse_str(&b.message_id).is_ok_and(|u| *u.as_bytes() == id)
                    && verify_broadcast(&item.src, &b.ed_pub, &b.sig, &b.message_id, &b.sender_name, &b.text, b.ts);
                // The sender signed the time, so nobody can keep an old alarm going.
                let age = now_epoch().saturating_sub(b.ts);
                if !real || age > carry::KEEP_BROADCAST_SECS + carry::CLOCK_SLACK_SECS {
                    return false;
                }
                self.mark_seen(&id);
                // No way around the limit on live ones: a sender can't alarm people without end.
                let too_many = !self.guard.is_trusted(&item.src)
                    && self.store.carry_broadcasts_of(&item.src) >= carry::MAX_SHOWN_PER_SOURCE;
                if !quiet && !too_many {
                    self.on_broadcast(item.src.clone(), hops, b, &arr);
                }
                self.keep_carried(id, &item.src, None, item.body, left.min(carry::KEEP_BROADCAST_SECS), true);
            }
            Body::Group(g) => {
                let outcome = if quiet { GroupOutcome::Done } else { self.on_group_envelope(&item.src, hops, &g, &arr) };
                if outcome == GroupOutcome::Rubbish {
                    return false;
                }
                self.mark_seen(&id);
                let delivered = outcome == GroupOutcome::Done;
                self.keep_carried(id, &item.src, Some(g.group_id), item.body, left.min(carry::KEEP_GROUP_SECS), delivered);
            }
            _ => return false,
        }
        true
    }

    /// Tells the other neighbours about messages `from` just brought, as a flood would: those it
    /// reaches itself hear it from there.
    fn pass_on_carried(&self, from: &str, ids: &[carry::Id]) {
        if ids.is_empty() {
            return;
        }
        let now = Instant::now();
        let tell: Vec<(String, Vec<carry::Id>)> = match self.routes.lock() {
            Ok(r) => r
                .neighbors()
                .into_iter()
                .filter(|(n, l)| n != from && l.radio().is_none() && r.app_of(n).is_some_and(understands_v12))
                .map(|(n, _)| {
                    let new = ids.iter().filter(|id| !r.flood_covered(&id[..], from, &n, now)).copied().collect();
                    (n, new)
                })
                .collect(),
            Err(_) => return,
        };
        for (n, ids) in tell.into_iter().filter(|(_, ids)| !ids.is_empty()) {
            self.send_on_link(&n, Body::Carry(CarryOp::Have { met: false, ids: carry::join_ids(&ids) }));
        }
    }

    /// The group's key (or members) changed: opens what was waiting for it.
    fn open_carried(self: &Arc<Self>, group_id: &str) {
        let arr = Arrival { from_mailbox: true, ..Arrival::default() };
        for row in self.store.carry_unopened(group_id, now_epoch()) {
            let body = row.body.as_deref().and_then(|b| rmp_serde::from_slice::<Body>(b).ok());
            let Some(Body::Group(g)) = body else { continue };
            let quiet = self.guard.is_blocked(&row.src);
            match if quiet { GroupOutcome::Done } else { self.on_group_envelope(&row.src, 1, &g, &arr) } {
                GroupOutcome::Done => self.store.carry_opened(&row.id),
                GroupOutcome::Rubbish => self.store.carry_drop(&row.id),
                GroupOutcome::Closed => {}
            }
        }
    }

    // ---------------------------------------------------------------------
    // Mailbox (0.8.0): sealed messages kept by other devices for a peer who is away
    // ---------------------------------------------------------------------

    /// Leaves a message whose recipient has been away a while with up to `MAIL_HOLDERS`
    /// reachable 0.8.0+ devices, sealed so only the recipient can read it.
    fn maybe_deposit(self: &Arc<Self>, item: &OutboxItem, now: u64) {
        // An SOS, and the news that it is over, don't wait.
        let urgent = item.text.starts_with(SOS_TEXT) || item.text.starts_with(SAFE_TEXT);
        if !urgent && now.saturating_sub(item.queued_at) < self.mail_after.load(Ordering::Relaxed) {
            return;
        }
        let Some((key, _)) = self.store.peer_key(&item.recipient_id) else { return };
        let asked = self.store.deposits(&item.message_id);
        // Devices that keep it, or were asked a moment ago.
        let kept = asked
            .iter()
            .filter(|(_, a, at)| match a {
                Deposit::Held => true,
                Deposit::Waiting => now.saturating_sub(*at) < MAIL_ANSWER_SECS,
                Deposit::Refused => false,
            })
            .count();
        if kept >= MAIL_HOLDERS {
            return;
        }
        // Those to leave alone now; one that never answered may be asked again, after the others.
        let skip = |id: &str| {
            asked.iter().any(|(h, a, at)| {
                h == id
                    && match a {
                        Deposit::Held => true,
                        Deposit::Waiting => now.saturating_sub(*at) < MAIL_ANSWER_SECS,
                        Deposit::Refused => now.saturating_sub(*at) < MAIL_REFUSED_SECS,
                    }
            })
        };
        let mut holders: Vec<(bool, u8, String)> = match self.routes.lock() {
            Ok(r) => r
                .list()
                .into_iter()
                .filter(|p| {
                    p.peer_id != item.recipient_id
                        && understands_v8(&p.app_version)
                        && !p.slow_route
                        && !skip(&p.peer_id)
                        && !self.guard.is_blocked(&p.peer_id)
                })
                .map(|p| (asked.iter().any(|(h, ..)| *h == p.peer_id), p.hop_count, p.peer_id))
                .collect(),
            Err(_) => return,
        };
        if holders.is_empty() {
            return;
        }
        holders.sort();
        holders.truncate(MAIL_HOLDERS - kept);
        let payloads: Vec<(String, SecurePayload)> = if item.voice {
            match self.clip_parts(&item.message_id, &item.sender_name, item.timestamp) {
                Some(parts) => parts.into_iter().map(|p| (format!("{}:{}", item.message_id, p.part), SecurePayload::ClipPart(p))).collect(),
                None => return,
            }
        } else {
            vec![(
                item.message_id.clone(),
                SecurePayload::Chat {
                    message_id: item.message_id.clone(),
                    sender_name: item.sender_name.clone(),
                    text: item.text.clone(),
                    ts: item.timestamp,
                },
            )]
        };
        let mut sealed = Vec::with_capacity(payloads.len());
        for (mail_id, p) in payloads {
            let Ok(payload) = rmp_serde::to_vec(&p) else { return };
            let sig = self.crypto.identity.sign(&mail_signing_input(&item.recipient_id, now, &payload));
            let inner = MailInner {
                from: self.id.clone(),
                ed_pub: self.crypto.identity.ed_public.to_vec(),
                ts: now,
                payload,
                sig: sig.to_vec(),
            };
            let Some(bytes) = rmp_serde::to_vec(&inner).ok().and_then(|b| mail_seal(&key, &b)) else { return };
            sealed.push((mail_id, bytes));
        }
        for (_, _, holder) in holders {
            self.store.note_deposit(&item.message_id, &holder, now);
            for (mail_id, bytes) in &sealed {
                self.spawn_secure(
                    holder.clone(),
                    SecurePayload::Mail(MailOp::Deposit {
                        mail_id: mail_id.clone(),
                        to: item.recipient_id.clone(),
                        expires: now + MAIL_EXPIRY_SECS,
                        sealed: bytes.clone(),
                    }),
                );
            }
        }
    }

    fn on_mail(self: &Arc<Self>, src: String, hops: u8, op: MailOp, arr: &Arrival) {
        let now = now_epoch();
        match op {
            MailOp::Deposit { mail_id, to, expires, sealed } => {
                if to == self.id {
                    // Left with us, who it is for: read it now.
                    self.open_mail(&src, vec![MailItem { mail_id, sealed }], hops, arr, false);
                    return;
                }
                let kept = self.mailbox_on.load(Ordering::Relaxed)
                    && valid_peer_id(&to)
                    && to != src
                    && !mail_id.is_empty()
                    && mail_id.len() <= 64
                    && self.guard.allow_mail(&src, self.now_ms())
                    && self.store.keep_mail(&mail_id, &to, &src, &sealed, expires.min(now + MAIL_EXPIRY_SECS), now);
                let ids = vec![mail_id];
                let answer = if kept { MailOp::Held { mail_ids: ids } } else { MailOp::Refused { mail_ids: ids } };
                self.spawn_secure(src, SecurePayload::Mail(answer));
                if kept {
                    self.offer_mail(&to, false);
                }
            }
            MailOp::Held { mail_ids } => {
                let ids = message_ids_of(&mail_ids);
                self.store.deposit_answer(&src, &ids, true);
                for id in ids {
                    if self.store.set_status(&id, DeliveryStatus::Held, None) {
                        self.handler.on_message_status(id, DeliveryStatus::Held);
                    }
                }
            }
            MailOp::Refused { mail_ids } => self.store.deposit_answer(&src, &message_ids_of(&mail_ids), false),
            MailOp::Deliver { items } => self.open_mail(&src, items, hops, arr, true),
            MailOp::Taken { mail_ids } => {
                self.store.mail_taken(&src, &mail_ids);
                self.offer_mail(&src, true);
            }
        }
    }

    /// Mail handed over by `holder` (or deposited with us directly): each item is opened,
    /// checked and taken in as if it came from its sender, who is owed a delivery receipt.
    fn open_mail(self: &Arc<Self>, holder: &str, items: Vec<MailItem>, hops: u8, arr: &Arrival, answer: bool) {
        let arr = Arrival { from_mailbox: answer, ..arr.clone() };
        let mut taken = Vec::new();
        for it in items.into_iter().take(64) {
            taken.push(it.mail_id);
            let Some(plain) = self.crypto.identity.mail_open(&it.sealed) else { continue };
            let Ok(m) = rmp_serde::from_slice::<MailInner>(&plain) else { continue };
            if m.from == self.id
                || !valid_peer_id(&m.from)
                || self.guard.is_blocked(&m.from)
                || !verify_mail(&m.from, &m.ed_pub, &m.sig, &self.id, m.ts, &m.payload)
            {
                continue;
            }
            if let Ok(k) = <[u8; 32]>::try_from(m.ed_pub.as_slice()) {
                self.remember_key(&m.from, &k);
            }
            match rmp_serde::from_slice::<SecurePayload>(&m.payload) {
                Ok(SecurePayload::Chat { message_id, sender_name, text, ts }) => {
                    let chat = BatchedChat { message_id, sender_name, text, ts };
                    if self.accept_chat(&m.from, hops, &chat, &arr) {
                        self.store.owe_ack(&m.from, &chat.message_id);
                    }
                }
                Ok(SecurePayload::ClipPart(cp)) => {
                    if let Some(id) = self.on_clip_part(&m.from, hops, cp, None, &arr) {
                        self.store.owe_ack(&m.from, &id);
                    }
                }
                _ => {}
            }
        }
        if answer && !taken.is_empty() {
            self.spawn_secure(holder.to_string(), SecurePayload::Mail(MailOp::Taken { mail_ids: taken }));
        }
        self.outbox_kick.notify_one(); // sends the receipts owed, if the senders are reachable
    }

    /// Hands mail kept here to `to` when it is reachable (at most every `MAIL_REOFFER` unless
    /// `now` is set).
    fn offer_mail(self: &Arc<Self>, to: &str, now: bool) {
        let reachable = self
            .routes
            .lock()
            .ok()
            .and_then(|r| r.app_of(to).map(understands_v8))
            .unwrap_or(false)
            && !self.routes.lock().map(|r| r.is_slow(to)).unwrap_or(true);
        if !reachable {
            return;
        }
        if let Ok(mut m) = self.mail_offered.lock() {
            if !now && m.get(to).is_some_and(|t| t.elapsed() < MAIL_REOFFER) {
                return;
            }
            m.insert(to.to_string(), Instant::now());
        }
        let items: Vec<MailItem> = self
            .store
            .mail_for(to, now_epoch(), MAIL_BATCH_BYTES)
            .into_iter()
            .map(|m| MailItem { mail_id: m.mail_id, sealed: m.sealed })
            .collect();
        if !items.is_empty() {
            self.spawn_secure(to.to_string(), SecurePayload::Mail(MailOp::Deliver { items }));
        }
    }

    /// Drops voice messages that never finished arriving.
    fn mail_tick(self: &Arc<Self>) {
        if let Ok(mut m) = self.clips_in.lock() {
            m.retain(|_, p| p.created.elapsed() < CLIP_PARTIAL_TTL);
        }
        if let Ok(mut m) = self.mail_offered.lock() {
            m.retain(|_, t| t.elapsed() < MAIL_REOFFER * 10);
        }
    }

    /// Delivery receipts for mail, sent once the sender is reachable.
    fn send_owed_acks(self: &Arc<Self>) {
        for (peer, ids) in self.store.owed_acks(MAX_BATCH as u32) {
            if !self.routes.lock().map(|r| r.contains(&peer)).unwrap_or(false) {
                continue;
            }
            let me = self.clone();
            self.rt.spawn(async move {
                if me.send_secure(&peer, &SecurePayload::Acks { message_ids: ids.clone() }).await.is_ok() {
                    me.store.acks_sent(&peer, &ids);
                }
            });
        }
    }

    // ---------------------------------------------------------------------
    // Ping (0.8.0)
    // ---------------------------------------------------------------------

    async fn ping(self: &Arc<Self>, peer: &str) -> Result<PingResult, TerraLinkError> {
        self.ensure_session(peer).await?;
        let nonce = u64::from_le_bytes(random_bytes::<8>());
        let (tx, rx) = oneshot::channel();
        if let Ok(mut p) = self.pings.lock() {
            p.retain(|_, (_, tx)| !tx.is_closed());
            p.insert(nonce, (peer.to_string(), tx));
        }
        let started = Instant::now();
        let sent = self.send_secure(peer, &SecurePayload::Ping { nonce }).await;
        let reply = match sent {
            Ok(()) => timeout(PING_TIMEOUT, rx).await.ok().and_then(Result::ok),
            Err(_) => None,
        };
        let rtt = started.elapsed();
        if let Ok(mut p) = self.pings.lock() {
            p.remove(&nonce);
        }
        Ok(match reply {
            Some((there, back, arr)) => {
                self.record_rtt(peer, rtt);
                PingResult {
                    rtt_ms: Some((rtt.as_secs_f32() * 10_000.0).round() / 10.0),
                    hops_there: there,
                    hops_back: back,
                    route: if arr.link.is_empty() { String::new() } else { arrival_label(&arr) },
                    signal: arr.rssi.map(dbm_label),
                }
            }
            None => PingResult { rtt_ms: None, hops_there: 0, hops_back: 0, route: String::new(), signal: None },
        })
    }

    // ---------------------------------------------------------------------
    // Ring and SOS (1.1.0)
    // ---------------------------------------------------------------------

    fn reach(&self, peer: &str) -> Reach {
        let Ok(r) = self.routes.lock() else { return Reach::Away };
        match r.app_of(peer) {
            None => Reach::Away,
            Some(app) if !understands_v11(app) => Reach::Old,
            Some(_) if r.is_slow(peer) => Reach::Slow,
            Some(_) => Reach::Good,
        }
    }

    /// Only a trusted person's alerts count. Anyone else gets no reply, so they can't find out.
    fn on_alert_op(self: &Arc<Self>, src: &str, op: AlertOp) {
        if !self.guard.is_trusted(src) || self.guard.is_blocked(src) {
            return;
        }
        let now = Instant::now();
        let out = {
            let Ok(mut a) = self.alerts.lock() else { return };
            match op {
                AlertOp::Start { id, kind, epoch, location } => {
                    let location = location
                        .filter(|(lat, lon, _)| crate::location::valid(*lat, *lon))
                        .map(|(latitude, longitude, accuracy_m)| SharedLocation { latitude, longitude, accuracy_m });
                    a.on_start(now, src, (id, kind, epoch.min(now_epoch()), location), self.loud_alerts.load(Ordering::Relaxed))
                }
                AlertOp::State { id, state } => a.on_state(now, src, id, state),
                AlertOp::Stop { id } => a.on_stop(src, id),
            }
        };
        self.carry_out(out);
        self.alert_kick.notify_one();
    }

    fn drop_alerts_from(self: &Arc<Self>, peer: &str) {
        let out = self.alerts.lock().map(|mut a| a.end_from(peer)).unwrap_or_default();
        self.carry_out(out);
    }

    fn carry_out(self: &Arc<Self>, out: Vec<Out>) {
        let mut sos = false;
        for o in out {
            match o {
                Out::Send(peer, op) => self.spawn_secure(peer, SecurePayload::Alert(op)),
                Out::Incoming(mut alert) => {
                    alert.name = self.peer_name(&alert.peer_id);
                    self.handler.on_alert(alert);
                }
                Out::State(peer, AlertKind::Ring, state) => self.handler.on_ring_state(peer, state),
                Out::State(_, AlertKind::Sos, _) => sos = true,
                Out::SosOver => {
                    self.save_sos();
                    sos = true;
                }
            }
        }
        if sos {
            self.handler.on_sos_changed();
        }
    }

    /// A direct message to each of them.
    fn tell(self: &Arc<Self>, people: &[String], text: &str, location: Option<SharedLocation>) {
        let text = location
            .and_then(|l| {
                crate::with_location(text.into(), l.latitude, l.longitude, l.accuracy_m.map(f64::from)).ok()
            })
            .unwrap_or_else(|| text.into());
        for p in people {
            let _ = self.send_direct(p, &text);
        }
    }

    fn save_sos(&self) {
        let sos = self.alerts.lock().ok().and_then(|a| a.sos());
        let value = sos.map_or(String::new(), |(id, epoch, l)| {
            let at = l.map(|l| format!("{};{};{}", l.latitude, l.longitude, l.accuracy_m.map_or(String::new(), |a| a.to_string())));
            format!("{id};{epoch};{}", at.unwrap_or_default())
        });
        self.store.set_setting(SETTING_SOS, &value);
    }

    // ---------------------------------------------------------------------
    // Groups
    // ---------------------------------------------------------------------

    fn group_info(&self, g: &Group) -> GroupInfo {
        let r = self.routes.lock().ok();
        let mut members: Vec<GroupMember> = g
            .members
            .iter()
            .map(|m| {
                let is_me = m.id == self.id;
                let reachable = !is_me && r.as_ref().is_some_and(|r| r.contains(&m.id));
                let can_call = reachable && !self.guard.is_blocked(&m.id) && r.as_ref().is_some_and(|r| path_in(r, &m.id).is_some());
                GroupMember {
                    peer_id: m.id.clone(),
                    display_name: if is_me { self.name() } else { m.name.clone() },
                    is_me,
                    is_reachable: reachable,
                    can_call,
                }
            })
            .collect();
        members.sort_by_key(|m| m.peer_id != g.admin);
        let can_call = !g.left && members.iter().any(|m| m.can_call);
        GroupInfo {
            group_id: g.id.clone(),
            name: g.name.clone(),
            admin_id: g.admin.clone(),
            is_admin: g.admin == self.id,
            members,
            left: g.left,
            can_call,
        }
    }

    /// Tells the UI about a group, and remembers what it was told.
    fn emit_group(&self, info: GroupInfo) {
        if let Ok(mut shown) = self.groups_shown.lock() {
            shown.insert(info.group_id.clone(), info.clone());
        }
        self.handler.on_group_updated(info);
    }

    /// Re-sends the groups whose members' reachability or callability changed: those with any of
    /// `peers` in them, or every group when `peers` is empty. The call buttons follow it.
    fn refresh_groups_of(&self, peers: &[String]) {
        let affected: Vec<Group> = match self.groups.lock() {
            Ok(gs) => gs
                .values()
                .filter(|g| !g.left && (peers.is_empty() || g.members.iter().any(|m| peers.contains(&m.id))))
                .cloned()
                .collect(),
            Err(_) => return,
        };
        for g in affected {
            let info = self.group_info(&g);
            let changed = self
                .groups_shown
                .lock()
                .map(|shown| shown.get(&g.id) != Some(&info))
                .unwrap_or(false);
            if changed {
                self.emit_group(info);
            }
        }
    }

    fn group_info_by_id(&self, group_id: &str) -> Option<GroupInfo> {
        let g = self.groups.lock().ok()?.get(group_id).cloned()?;
        Some(self.group_info(&g))
    }

    fn list_groups(&self) -> Vec<GroupInfo> {
        let mut gs: Vec<Group> = self.groups.lock().map(|g| g.values().cloned().collect()).unwrap_or_default();
        gs.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| a.id.cmp(&b.id)));
        let infos: Vec<GroupInfo> = gs.iter().map(|g| self.group_info(g)).collect();
        if let Ok(mut shown) = self.groups_shown.lock() {
            for i in &infos {
                shown.insert(i.group_id.clone(), i.clone());
            }
        }
        infos
    }

    /// Trusted peers to add, with their names. Anyone else is refused: groups are for trusted peers.
    fn group_candidates(&self, member_ids: &[String]) -> Result<Vec<(String, String)>, TerraLinkError> {
        let mut out: Vec<(String, String)> = Vec::new();
        for id in member_ids {
            if id == &self.id || out.iter().any(|(m, _)| m == id) {
                continue;
            }
            if !valid_peer_id(id) || !self.guard.is_trusted(id) || self.guard.is_blocked(id) {
                return Err(TerraLinkError::InvalidInput);
            }
            out.push((id.clone(), self.peer_name(id)));
        }
        Ok(out)
    }

    /// Admin only: runs `change` on the group, saves it, and tells every member.
    fn admin_change(
        self: &Arc<Self>,
        group_id: &str,
        change: impl FnOnce(&mut Group) -> Result<(), TerraLinkError>,
    ) -> Result<GroupInfo, TerraLinkError> {
        let g = {
            let mut gs = self.groups.lock().map_err(|_| TerraLinkError::NetworkFailure)?;
            let g = gs.get_mut(group_id).filter(|g| !g.left).ok_or(TerraLinkError::GroupNotFound)?;
            if g.admin != self.id {
                return Err(TerraLinkError::NotGroupAdmin);
            }
            change(g)?;
            g.clone()
        };
        self.store.save_group(&g);
        self.push_group(&g);
        let info = self.group_info(&g);
        self.emit_group(info.clone());
        Ok(info)
    }

    /// Admin: sends the group as it is now to members that haven't confirmed it.
    fn push_group(self: &Arc<Self>, g: &Group) {
        let update = g.update();
        let reachable: Vec<String> = match self.routes.lock() {
            Ok(r) => g.unacked(&self.id).into_iter().filter(|m| r.contains(m)).collect(),
            Err(_) => return,
        };
        let now = Instant::now();
        if let Ok(mut sent) = self.group_sent.lock() {
            for m in &reachable {
                sent.insert((g.id.clone(), m.clone()), now);
            }
        }
        for m in reachable {
            self.spawn_secure(m, SecurePayload::Group(update.clone()));
        }
    }

    fn create_group(self: &Arc<Self>, name: &str, member_ids: &[String]) -> Result<GroupInfo, TerraLinkError> {
        if self.is_stopped() {
            return Err(TerraLinkError::NotRunning);
        }
        let members = self.group_candidates(member_ids)?;
        if members.is_empty() {
            return Err(TerraLinkError::InvalidInput);
        }
        if members.len() + 1 > MAX_MEMBERS {
            return Err(TerraLinkError::GroupFull);
        }
        let g = Group::create(name, &self.id, &self.name(), &members, now_epoch());
        if !self.store.save_group(&g) {
            return Err(TerraLinkError::StorageFailure);
        }
        if let Ok(mut gs) = self.groups.lock() {
            gs.insert(g.id.clone(), g.clone());
        }
        self.push_group(&g);
        let info = self.group_info(&g);
        self.emit_group(info.clone());
        Ok(info)
    }

    fn add_group_members(self: &Arc<Self>, group_id: &str, member_ids: &[String]) -> Result<GroupInfo, TerraLinkError> {
        let admin = self.groups.lock().ok().and_then(|gs| gs.get(group_id).filter(|g| !g.left).map(|g| g.admin == self.id));
        match admin {
            None => return Err(TerraLinkError::GroupNotFound),
            Some(false) => return Err(TerraLinkError::NotGroupAdmin),
            Some(true) => {}
        }
        let members = self.group_candidates(member_ids)?;
        // Someone removed earlier who never heard of it must not be told now.
        for (id, _) in &members {
            self.clear_notice(group_id, id);
        }
        self.admin_change(group_id, |g| {
            let new = members.iter().filter(|(id, _)| !g.is_member(id)).count();
            if g.members.len() + new > MAX_MEMBERS {
                return Err(TerraLinkError::GroupFull);
            }
            g.add(&members, now_epoch());
            Ok(())
        })
    }

    fn remove_group_member(self: &Arc<Self>, group_id: &str, peer_id: &str) -> Result<GroupInfo, TerraLinkError> {
        let info = self.admin_change(group_id, |g| {
            if g.remove(peer_id, now_epoch()) {
                Ok(())
            } else {
                Err(TerraLinkError::InvalidInput)
            }
        })?;
        self.post_notice(group_id, peer_id, NoticeKind::Removed, 0);
        Ok(info)
    }

    fn rename_group(self: &Arc<Self>, group_id: &str, name: &str) -> Result<GroupInfo, TerraLinkError> {
        self.admin_change(group_id, |g| {
            g.rename(name);
            Ok(())
        })
    }

    /// Leaves the group. The admin leaving ends it for everyone.
    fn leave_group(self: &Arc<Self>, group_id: &str) -> Result<(), TerraLinkError> {
        self.leave_quietly(group_id)?;
        self.handler.on_group_removed(group_id.to_string());
        Ok(())
    }

    /// Leaves without telling the UI; the others hear of it now, or when they are back in reach.
    fn leave_quietly(self: &Arc<Self>, group_id: &str) -> Result<(), TerraLinkError> {
        let g = {
            let mut gs = self.groups.lock().map_err(|_| TerraLinkError::NetworkFailure)?;
            let g = gs.get_mut(group_id).filter(|g| !g.left).ok_or(TerraLinkError::GroupNotFound)?;
            let before = g.clone();
            g.forget_keys();
            self.store.save_group(g);
            before
        };
        if !self.mailbox_on.load(Ordering::Relaxed) {
            self.store.carry_only_groups(&self.my_groups());
        }
        if g.admin == self.id {
            for m in g.members.iter().filter(|m| m.id != self.id) {
                self.post_notice(group_id, &m.id, NoticeKind::Removed, g.epoch);
            }
        } else {
            self.post_notice(group_id, &g.admin, NoticeKind::Leave, g.epoch);
        }
        Ok(())
    }

    /// Leaves the group if still in it, then forgets it and its messages. Works without the
    /// admin, who may have uninstalled the app and never come back.
    fn delete_group(self: &Arc<Self>, group_id: &str) -> Result<(), TerraLinkError> {
        let g = self
            .groups
            .lock()
            .map_err(|_| TerraLinkError::NetworkFailure)?
            .get(group_id)
            .cloned()
            .ok_or(TerraLinkError::GroupNotFound)?;
        // A call still running would write its history entry after the group is gone.
        if self.call.lock().ok().is_some_and(|c| c.as_ref().is_some_and(|s| s.group_id.as_deref() == Some(group_id))) {
            self.end_call();
        }
        if !g.left {
            self.leave_quietly(group_id)?;
        } else if g.admin != self.id && !self.has_notice(group_id, &g.admin) {
            // Left on an older version, whose only message to the admin may have been lost.
            self.post_notice(group_id, &g.admin, NoticeKind::Leave, g.epoch);
        }
        if !self.store.delete_group(group_id) {
            return Err(TerraLinkError::StorageFailure);
        }
        if let Ok(mut gs) = self.groups.lock() {
            gs.remove(group_id);
        }
        if let Ok(mut shown) = self.groups_shown.lock() {
            shown.remove(group_id);
        }
        if let Ok(mut sent) = self.group_sent.lock() {
            sent.retain(|(g, _), _| g != group_id);
        }
        self.handler.on_group_removed(group_id.to_string());
        Ok(())
    }

    // Group notices: kept until the other side is in reach.

    fn has_notice(&self, group_id: &str, peer: &str) -> bool {
        self.group_notices.lock().is_ok_and(|ns| ns.contains_key(&(group_id.to_string(), peer.to_string())))
    }

    fn clear_notice(&self, group_id: &str, peer: &str) {
        let had = self.group_notices.lock().is_ok_and(|mut ns| ns.remove(&(group_id.to_string(), peer.to_string())).is_some());
        if had {
            self.store.delete_notice(group_id, peer);
        }
    }

    /// Keeps a notice for `peer` and sends it now if they are in reach.
    fn post_notice(self: &Arc<Self>, group_id: &str, peer: &str, kind: NoticeKind, epoch: u32) {
        let n = Notice { group_id: group_id.to_string(), peer: peer.to_string(), kind, epoch, pending: true };
        self.store.save_notice(&n);
        if let Ok(mut ns) = self.group_notices.lock() {
            ns.insert((n.group_id.clone(), n.peer.clone()), (n, None));
        }
        self.send_notices();
    }

    /// Sends the pending notices whose peers are in reach, each at most every GROUP_RESEND.
    fn send_notices(self: &Arc<Self>) {
        let due: Vec<Notice> = {
            let Ok(r) = self.routes.lock() else { return };
            let Ok(mut ns) = self.group_notices.lock() else { return };
            ns.values_mut()
                .filter(|(n, tried)| {
                    n.pending
                        && tried.is_none_or(|t| t.elapsed() >= GROUP_RESEND)
                        && r.contains(&n.peer)
                        && r.app_of(&n.peer).is_some_and(understands_groups)
                })
                .map(|(n, tried)| {
                    *tried = Some(Instant::now());
                    n.clone()
                })
                .collect()
        };
        for n in due {
            let me = self.clone();
            self.rt.spawn(async move {
                if me.send_secure(&n.peer, &SecurePayload::Group(n.control())).await.is_ok() {
                    me.notice_sent(&n);
                }
            });
        }
    }

    /// `n` is on its way. A `Removed` is done with; a `Leave` stays to turn down older updates.
    fn notice_sent(&self, n: &Notice) {
        let Ok(mut ns) = self.group_notices.lock() else { return };
        let key = (n.group_id.clone(), n.peer.clone());
        // Cleared or replaced meanwhile.
        if ns.get(&key).is_none_or(|(now, _)| now != n) {
            return;
        }
        if n.kind == NoticeKind::Removed {
            ns.remove(&key);
            self.store.delete_notice(&n.group_id, &n.peer);
        } else if let Some((now, _)) = ns.get_mut(&key) {
            now.pending = false;
            self.store.save_notice(now);
        }
    }

    fn send_group_message(self: &Arc<Self>, group_id: &str, text: &str) -> Result<String, TerraLinkError> {
        if self.is_stopped() {
            return Err(TerraLinkError::NotRunning);
        }
        let text = Self::validate_text(text)?;
        let (key, epoch, members) = {
            let gs = self.groups.lock().map_err(|_| TerraLinkError::NetworkFailure)?;
            let g = gs.get(group_id).filter(|g| !g.left && g.is_member(&self.id)).ok_or(TerraLinkError::GroupNotFound)?;
            let members: Vec<String> = g.members.iter().map(|m| m.id.clone()).filter(|m| *m != self.id).collect();
            (g.key, g.epoch, members)
        };
        let message_id = Uuid::new_v4().to_string();
        let ts = now_epoch();
        let name = self.name();
        let sig = self.crypto.identity.sign(&group_signing_input(group_id, &message_id, &name, &text, ts));
        let plain = GroupMsg {
            message_id: message_id.clone(),
            sender_name: name.clone(),
            text: text.clone(),
            ts,
            ed_pub: self.crypto.identity.ed_public.to_vec(),
            sig: sig.to_vec(),
            clip: None,
        };
        let bytes = rmp_serde::to_vec(&plain).map_err(|_| TerraLinkError::InvalidInput)?;
        let (nonce, sealed) =
            group_seal(&key, epoch, group_id, &self.id, &bytes).ok_or(TerraLinkError::NetworkFailure)?;
        let msg = ChatMessage {
            message_id: message_id.clone(),
            sender_id: self.id.clone(),
            sender_name: name,
            recipient_id: None,
            text,
            timestamp_epoch: ts,
            hops: 0,
            is_outgoing: true,
            status: DeliveryStatus::Sent,
            call: None,
            is_request: false,
            group_id: Some(group_id.to_string()),
            voice: None,
            receipts: no_receipts_yet(&members),
        };
        self.store.insert_for_group(&msg, None, &members)?;
        self.originate(None, Body::Group(GroupEnvelope { group_id: group_id.to_string(), epoch, nonce, sealed }));
        self.handler.on_message_received(msg);
        Ok(message_id)
    }

    /// A flooded group message: shown when this device is a member holding that epoch's key and
    /// the sender is a member who signed it.
    fn on_group_envelope(self: &Arc<Self>, src: &str, hops: u8, env: &GroupEnvelope, arr: &Arrival) -> GroupOutcome {
        let now = now_epoch();
        let key = {
            let Ok(gs) = self.groups.lock() else { return GroupOutcome::Closed };
            let Some(g) = gs.get(&env.group_id).filter(|g| !g.left) else { return GroupOutcome::Closed };
            let key = g.key_for(env.epoch, now).or_else(|| self.store.old_group_key(&env.group_id, env.epoch, now));
            match key {
                Some(k) if g.is_member(src) => k,
                // The key, or news of a member, may still be on its way.
                _ => return GroupOutcome::Closed,
            }
        };
        let Some(plain) = group_open(&key, env.epoch, &env.group_id, src, &env.nonce, &env.sealed) else {
            return GroupOutcome::Rubbish;
        };
        let Ok(m) = rmp_serde::from_slice::<GroupMsg>(&plain) else { return GroupOutcome::Rubbish };
        if m.text.is_empty() || m.text.len() > MAX_TEXT_BYTES || Uuid::parse_str(&m.message_id).is_err() {
            return GroupOutcome::Rubbish;
        }
        if !verify_group_msg(src, &env.group_id, &m.ed_pub, &m.sig, &m.message_id, &m.sender_name, &m.text, m.ts) {
            return GroupOutcome::Rubbish;
        }
        if let Ok(k) = <[u8; 32]>::try_from(m.ed_pub.as_slice()) {
            self.remember_key(src, &k);
        }
        // A part of a voice message: the signed text is the part's digest.
        if let Some(cp) = m.clip {
            if cp.message_id != m.message_id || m.text != clip_digest(&cp) {
                return GroupOutcome::Rubbish;
            }
            if let Some(id) = self.on_clip_part(src, hops, cp, Some(env.group_id.clone()), arr) {
                self.owe_group_receipt(src, &id);
            }
            return GroupOutcome::Done;
        }
        let msg = ChatMessage {
            message_id: m.message_id,
            sender_id: src.to_string(),
            sender_name: clean_name(&m.sender_name),
            recipient_id: None,
            text: m.text,
            timestamp_epoch: m.ts,
            hops,
            is_outgoing: false,
            status: DeliveryStatus::Delivered,
            call: None,
            is_request: false,
            group_id: Some(env.group_id.clone()),
            voice: None,
            receipts: None,
        };
        let id = msg.message_id.clone();
        if self.store.insert_arrived(&msg, Some(arr)).unwrap_or(false) {
            self.handler.on_message_received(msg);
        }
        self.owe_group_receipt(src, &id);
        GroupOutcome::Done
    }

    /// Membership and keys from another device, inside its Noise session.
    fn on_group_control(self: &Arc<Self>, src: String, c: GroupControl) {
        let now = now_epoch();
        match c {
            GroupControl::Update { group_id, name, admin, epoch, version, key, members } => {
                let Ok(key) = <[u8; 32]>::try_from(key.as_slice()) else { return };
                if admin != src || group_id.len() != 32 || !group_id.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return;
                }
                if !members.iter().any(|m| m.id == self.id) {
                    return;
                }
                // This device left (and may have deleted) the group, and the admin hadn't heard
                // of it yet: tell them again. A later epoch is a new invitation.
                let refused = {
                    let Ok(mut ns) = self.group_notices.lock() else { return };
                    ns.get_mut(&(group_id.clone(), src.clone())).and_then(|(n, _)| n.refuses(epoch).then(|| n.clone()))
                };
                if let Some(n) = refused {
                    self.store.save_notice(&n);
                    let me = self.clone();
                    self.rt.spawn(async move {
                        // Counts as telling them, so that their next invitation is welcome.
                        if me.send_secure(&src, &SecurePayload::Group(n.control())).await.is_ok() {
                            me.notice_sent(&n);
                        }
                    });
                    return;
                }
                let changed = {
                    let Ok(mut gs) = self.groups.lock() else { return };
                    match gs.get_mut(&group_id) {
                        Some(g) => {
                            let applied = g.apply_update(&src, &name, epoch, version, key, &members, now);
                            applied.then(|| g.clone())
                        }
                        None => {
                            // A new group: from a peer this user would hear from.
                            if self.guard.is_blocked(&src) || (self.guard.trusted_only() && !self.guard.is_trusted(&src)) {
                                return;
                            }
                            if gs.len() >= MAX_GROUPS {
                                return;
                            }
                            let g = Group::from_update(&group_id, &src, &name, epoch, version, key, &members, now);
                            gs.insert(group_id.clone(), g.clone());
                            Some(g)
                        }
                    }
                };
                // A stale or repeated update is confirmed too: the earlier Ack may have been lost.
                let current = self.groups.lock().ok().and_then(|gs| gs.get(&group_id).map(|g| g.version));
                if let Some(g) = changed {
                    self.clear_notice(&group_id, &src);
                    self.store.save_group(&g);
                    self.emit_group(self.group_info(&g));
                    self.open_carried(&g.id);
                }
                if let Some(v) = current {
                    self.spawn_secure(src, SecurePayload::Group(GroupControl::Ack { group_id, version: v }));
                }
            }
            GroupControl::Ack { group_id, version } => {
                let saved = {
                    let Ok(mut gs) = self.groups.lock() else { return };
                    let Some(g) = gs.get_mut(&group_id).filter(|g| g.admin == self.id) else { return };
                    let v = g.version;
                    let Some(m) = g.members.iter_mut().find(|m| m.id == src) else { return };
                    m.acked = m.acked.max(version.min(v));
                    g.clone()
                };
                self.store.save_group(&saved);
            }
            GroupControl::Leave { group_id } => {
                let left = {
                    let Ok(mut gs) = self.groups.lock() else { return };
                    let Some(g) = gs.get_mut(&group_id).filter(|g| g.admin == self.id && !g.left) else { return };
                    g.remove(&src, now).then(|| g.clone())
                };
                if let Some(g) = left {
                    self.store.save_group(&g);
                    self.push_group(&g);
                    self.emit_group(self.group_info(&g));
                }
            }
            GroupControl::Removed { group_id } => {
                let removed = {
                    let Ok(mut gs) = self.groups.lock() else { return };
                    let Some(g) = gs.get_mut(&group_id).filter(|g| g.admin == src && !g.left) else { return };
                    g.forget_keys();
                    g.clone()
                };
                self.store.save_group(&removed);
                self.handler.on_group_removed(group_id);
            }
        }
    }

    /// Admin: re-sends each group to reachable members that haven't confirmed it, at most every
    /// GROUP_RESEND, so a member offline at the change still gets the key.
    fn group_tick(self: &Arc<Self>) {
        self.send_notices();
        let pending: Vec<(Group, Vec<String>)> = match self.groups.lock() {
            Ok(gs) => gs
                .values()
                .filter(|g| g.admin == self.id && !g.left)
                .map(|g| (g.clone(), g.unacked(&self.id)))
                .filter(|(_, u)| !u.is_empty())
                .collect(),
            Err(_) => return,
        };
        if pending.is_empty() {
            return;
        }
        let now = Instant::now();
        for (g, unacked) in pending {
            let due: Vec<String> = {
                let r = match self.routes.lock() {
                    Ok(r) => r,
                    Err(_) => return,
                };
                let Ok(mut sent) = self.group_sent.lock() else { return };
                sent.retain(|_, t| t.elapsed() < GROUP_RESEND * 4);
                unacked
                    .into_iter()
                    .filter(|m| r.contains(m) && r.app_of(m).is_some_and(understands_groups))
                    .filter(|m| {
                        let k = (g.id.clone(), m.clone());
                        let due = sent.get(&k).is_none_or(|t| t.elapsed() >= GROUP_RESEND);
                        if due {
                            sent.insert(k, now);
                        }
                        due
                    })
                    .collect()
            };
            for m in due {
                self.spawn_secure(m, SecurePayload::Group(g.update()));
            }
        }
    }

    // ---------------------------------------------------------------------
    // Calls
    // ---------------------------------------------------------------------

    /// How voice reaches `peer` now, with its IP for UDP voice; or why a call can't reach it.
    fn call_target(&self, peer: &str) -> Result<(VoicePath, Option<IpAddr>), TerraLinkError> {
        let r = self.routes.lock().map_err(|_| TerraLinkError::NetworkFailure)?;
        if let Some(p) = path_in(&r, peer) {
            return Ok((p, r.ip_of(peer)));
        }
        Err(if !r.contains(peer) {
            TerraLinkError::PeerNotFound
        } else if matches!(r.direct_link(peer), Some(LinkTarget::Ble(_) | LinkTarget::Lora { .. })) || r.is_slow(peer) {
            // LoRa, or a Bluetooth peer too old for calls over Bluetooth.
            TerraLinkError::VoiceNeedsWifi
        } else {
            TerraLinkError::PeerNotDirect
        })
    }

    /// A random session id that never looks like a relayed voice packet.
    fn new_session_id() -> u32 {
        loop {
            let id = u32::from_be_bytes(random_bytes::<4>());
            if (id >> 24) as u8 != RELAY_MAGIC {
                return id;
            }
        }
    }

    /// The peer sends keepalives (0.7.0+).
    fn sends_keepalive(&self, peer: &str) -> bool {
        self.routes.lock().ok().and_then(|r| r.app_of(peer).map(understands_groups)).unwrap_or(false)
    }

    fn start_call(self: &Arc<Self>, peer_id: &str, mode: CallMode) -> Result<(), TerraLinkError> {
        if self.is_stopped() {
            return Err(TerraLinkError::NotRunning);
        }
        if self.guard.is_blocked(peer_id) {
            return Err(TerraLinkError::PeerNotFound);
        }
        let target = self.call_target(peer_id)?;
        self.place_call(None, vec![(peer_id.to_string(), target)], mode)
    }

    /// Calls the group's members that a call reaches now (up to `MAX_STREAMS`); this device hosts.
    fn start_group_call(self: &Arc<Self>, group_id: &str, mode: CallMode) -> Result<(), TerraLinkError> {
        if self.is_stopped() {
            return Err(TerraLinkError::NotRunning);
        }
        let members: Vec<String> = {
            let gs = self.groups.lock().map_err(|_| TerraLinkError::NetworkFailure)?;
            let g = gs.get(group_id).filter(|g| !g.left && g.is_member(&self.id)).ok_or(TerraLinkError::GroupNotFound)?;
            g.members.iter().filter(|m| m.id != self.id).map(|m| m.id.clone()).collect()
        };
        let mut targets = Vec::new();
        let mut first_err = None;
        for m in members {
            if targets.len() >= MAX_STREAMS {
                break;
            }
            if self.guard.is_blocked(&m) {
                continue;
            }
            match self.call_target(&m) {
                Ok(t) => targets.push((m, t)),
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        if targets.is_empty() {
            return Err(first_err.unwrap_or(TerraLinkError::PeerNotFound));
        }
        self.place_call(Some(group_id.to_string()), targets, mode)
    }

    #[allow(clippy::type_complexity)]
    fn place_call(
        self: &Arc<Self>,
        group: Option<String>,
        targets: Vec<(String, (VoicePath, Option<IpAddr>))>,
        mode: CallMode,
    ) -> Result<(), TerraLinkError> {
        let host_id = match &group {
            Some(_) => self.id.clone(),
            None => targets[0].0.clone(),
        };
        let mut invites = Vec::new();
        let mut legs = Vec::new();
        for (i, (peer, (path, ip))) in targets.into_iter().enumerate() {
            let sid = Self::new_session_id();
            invites.push((peer.clone(), sid, random_bytes::<32>()));
            let keepalive = self.sends_keepalive(&peer);
            legs.push(Leg::new(peer, i as u8, Phase::RingingOut, sid, ip, Some(path), self.transport_label(Some(path)), keepalive));
        }
        {
            let mut c = self.call.lock().map_err(|_| TerraLinkError::NetworkFailure)?;
            if c.is_some() {
                return Err(TerraLinkError::CallInProgress);
            }
            *c = Some(CallSession {
                call_id: u64::from_be_bytes(random_bytes::<8>()),
                mode,
                outgoing: true,
                group_id: group.clone(),
                host: group.is_some(),
                host_id: host_id.clone(),
                roster: Vec::new(),
                connected_at: None,
                tx_task: None,
                legs,
                ringing_shown: false,
            });
        }
        self.handler.on_call_state_changed(host_id, CallState::RingingOutgoing, mode, group.clone());
        for (peer, sid, salt) in invites {
            self.spawn_invite(peer, sid, salt, mode, group.clone());
        }
        Ok(())
    }

    fn spawn_invite(self: &Arc<Self>, peer: String, session_id: u32, salt: [u8; 32], mode: CallMode, group: Option<String>) {
        let me = self.clone();
        self.rt.spawn(async move {
            let ok = me.ensure_session(&peer).await.is_ok();
            let hh = me.crypto.handshake_hash(&peer);
            let proceed = match me.call.lock() {
                Ok(mut c) => match c.as_mut().and_then(|s| s.leg_mut(&peer, session_id)) {
                    Some(l) if l.phase == Phase::RingingOut => {
                        if let (true, Some(hh)) = (ok, hh) {
                            l.cipher = Some(Arc::new(VoiceCipher::derive(&hh, &salt, &me.id, &peer)));
                            true
                        } else {
                            false
                        }
                    }
                    _ => return,
                },
                Err(_) => return,
            };
            let ptt = mode == CallMode::PushToTalk;
            let invite = SecurePayload::Signal(match &group {
                Some(g) => CallSignal::GroupInvite { session_id, salt: salt.to_vec(), ptt, group_id: g.clone() },
                None => CallSignal::Invite { session_id, salt: salt.to_vec(), ptt },
            });
            if !proceed || me.send_secure(&peer, &invite).await.is_err() {
                me.end_leg(&peer, session_id, CallState::Ended, EndCause::Failed);
                return;
            }
            // Builds before 0.5.2 never say they ring: the invite reaching them is the best sign.
            let app = me.routes.lock().ok().and_then(|r| r.info(&peer)).map(|i| i.app_version).unwrap_or_default();
            if !crate::mesh::sends_ringing(&app) {
                me.remote_ringing(&peer, session_id);
            }
        });
    }

    fn accept_call(self: &Arc<Self>) -> Result<(), TerraLinkError> {
        let (host, sid, mode, group) = {
            let mut c = self.call.lock().map_err(|_| TerraLinkError::NetworkFailure)?;
            match c.as_mut() {
                Some(s) if s.legs.len() == 1 && s.legs[0].phase == Phase::RingingIn => {
                    let now = Instant::now();
                    s.connected_at = Some(now);
                    let l = &mut s.legs[0];
                    l.phase = Phase::Connected;
                    l.last_rx = Some(now);
                    (l.peer_id.clone(), l.session_id, s.mode, s.group_id.clone())
                }
                _ => return Err(TerraLinkError::NoActiveCall),
            }
        };
        self.start_media();
        self.handler.on_call_state_changed(host.clone(), CallState::Connected, mode, group);
        // An answered call is wanted: the caller may redial right away.
        self.guard.call_answered(&host);
        self.spawn_secure(host, SecurePayload::Signal(CallSignal::Accept { session_id: sid }));
        Ok(())
    }

    fn reject_call(self: &Arc<Self>) {
        let target = self.call.lock().ok().and_then(|c| {
            c.as_ref()
                .filter(|s| s.legs.len() == 1 && s.legs[0].phase == Phase::RingingIn)
                .map(|s| (s.legs[0].peer_id.clone(), s.legs[0].session_id))
        });
        if let Some((peer, sid)) = target {
            self.spawn_secure(peer, SecurePayload::Signal(CallSignal::Reject { session_id: sid }));
            self.finish_call(CallState::Ended, EndCause::Local);
        }
    }

    fn end_call(self: &Arc<Self>) {
        let target = self.call.lock().ok().and_then(|c| {
            c.as_ref().map(|s| {
                let ringing_in = s.legs.len() == 1 && s.legs[0].phase == Phase::RingingIn;
                (ringing_in, s.legs.iter().map(|l| (l.peer_id.clone(), l.session_id)).collect::<Vec<_>>())
            })
        });
        let Some((ringing_in, legs)) = target else { return };
        if ringing_in {
            // Hanging up an unanswered incoming call is a decline.
            return self.reject_call();
        }
        if !self.is_stopped() {
            for (peer, sid) in legs {
                self.spawn_secure(peer, SecurePayload::Signal(CallSignal::End { session_id: sid }));
            }
        }
        self.finish_call(CallState::Ended, EndCause::Local);
    }

    fn set_ptt(self: &Arc<Self>, active: bool) {
        let targets: Vec<(String, u32)> = self
            .call
            .lock()
            .ok()
            .and_then(|c| {
                c.as_ref()
                    .filter(|s| s.mode == CallMode::PushToTalk)
                    .map(|s| s.connected().map(|l| (l.peer_id.clone(), l.session_id)).collect())
            })
            .unwrap_or_default();
        if targets.is_empty() || self.ptt_tx.swap(active, Ordering::Relaxed) == active {
            return;
        }
        for (peer, sid) in targets {
            let sig = if active {
                CallSignal::PttStart { session_id: sid }
            } else {
                CallSignal::PttStop { session_id: sid }
            };
            self.spawn_secure(peer, SecurePayload::Signal(sig));
        }
    }

    /// Ends one leg of the call. When it was the last, the call ends with `state` and `cause`;
    /// otherwise (a group call's host) the others carry on.
    fn end_leg(self: &Arc<Self>, peer: &str, sid: u32, state: CallState, cause: EndCause) {
        let (last, roster_changed) = {
            let Ok(mut c) = self.call.lock() else { return };
            let Some(s) = c.as_mut() else { return };
            let Some(i) = s.legs.iter().position(|l| l.peer_id == peer && l.session_id == sid) else { return };
            if s.legs.len() == 1 {
                (true, false)
            } else {
                let l = s.legs.remove(i);
                (false, l.phase == Phase::Connected)
            }
        };
        if last {
            self.finish_call(state, cause);
        } else if roster_changed {
            self.send_roster();
        }
    }

    /// Host of a group call: tells the members (and this device's UI) who is in the call.
    fn send_roster(self: &Arc<Self>) {
        let snapshot = self.call.lock().ok().and_then(|c| {
            c.as_ref().filter(|s| s.host).map(|s| {
                (s.participants(&self.id), s.connected().map(|l| (l.peer_id.clone(), l.session_id)).collect::<Vec<_>>())
            })
        });
        let Some((members, targets)) = snapshot else { return };
        for (peer, sid) in targets {
            self.spawn_secure(peer, SecurePayload::Signal(CallSignal::Roster { session_id: sid, members: members.clone() }));
        }
        self.handler.on_call_participants(members);
    }

    /// Ends the call, notifies the UI and writes a call-history entry.
    fn finish_call(&self, state: CallState, cause: EndCause) {
        let Some(s) = self.call.lock().ok().and_then(|mut c| c.take()) else { return };
        if let Some(t) = s.tx_task {
            t.abort();
        }
        for l in &s.legs {
            if let Some(link) = l.path.and_then(VoicePath::ble_link) {
                self.links.set_ble_realtime(link, false);
            }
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
            None => (if cause == EndCause::Local { CallOutcome::Declined } else { CallOutcome::Missed }, 0),
        };
        // The history entry first: whoever hears the call end can already read it.
        self.record_call(&s.host_id, s.outgoing, s.mode, outcome, secs, s.group_id.as_deref());
        self.handler.on_call_state_changed(s.host_id.clone(), state, s.mode, s.group_id.clone());
    }

    /// Stores a local call-history entry in the peer's (or group's) conversation and shows it.
    /// `peer` is the other device, or the host of a group call.
    fn record_call(&self, peer: &str, outgoing: bool, mode: CallMode, outcome: CallOutcome, secs: u32, group: Option<&str>) {
        let ptt = mode == CallMode::PushToTalk;
        let (label, kind) = match (group.is_some(), ptt) {
            (false, false) => ("Voice call", "voice call"),
            (false, true) => ("Walkie-talkie call", "walkie-talkie call"),
            (true, false) => ("Group call", "group call"),
            (true, true) => ("Group walkie-talkie", "group walkie-talkie call"),
        };
        let text = match outcome {
            CallOutcome::Completed => format!("{label} · {:02}:{:02}", secs / 60, secs % 60),
            CallOutcome::Declined if outgoing => format!("Declined {kind}"),
            CallOutcome::Declined => format!("You declined a {kind}"),
            CallOutcome::Missed => format!("Missed {kind}"),
            CallOutcome::Cancelled => format!("Cancelled {kind}"),
            CallOutcome::NoAnswer => format!("No answer · {kind}"),
            CallOutcome::Failed => format!("{label} failed"),
        };
        let peer_name = self.peer_name(peer);
        let msg = ChatMessage {
            message_id: Uuid::new_v4().to_string(),
            sender_id: if outgoing { self.id.clone() } else { peer.to_string() },
            sender_name: if outgoing { self.name() } else { peer_name },
            recipient_id: match group {
                Some(_) => None,
                None => Some(if outgoing { peer.to_string() } else { self.id.clone() }),
            },
            text,
            timestamp_epoch: now_epoch(),
            hops: 1,
            is_outgoing: outgoing,
            status: DeliveryStatus::Delivered,
            call: Some(CallRecord { mode, outcome, duration_secs: secs }),
            is_request: false,
            group_id: group.map(str::to_string),
            voice: None,
            receipts: None,
        };
        if self.store.insert_message(&msg).unwrap_or(false) {
            self.handler.on_message_received(msg);
        }
    }

    /// A peer's name: as it is reached now, else as remembered, else a short id.
    /// Who has an own group message: those who read it, then those who have it, by name.
    fn member_receipts(&self, message_id: &str) -> Vec<MemberReceipt> {
        let mut out: Vec<MemberReceipt> = self
            .store
            .group_receipts_of(message_id)
            .into_iter()
            .map(|(peer_id, delivered_at, read_at, app)| MemberReceipt {
                display_name: self.peer_name(&peer_id),
                needs_update: delivered_at.is_none() && !app.is_empty() && !understands_v13(&app),
                peer_id,
                delivered_at,
                read_at,
            })
            .collect();
        out.sort_by_cached_key(|m| (m.read_at.is_none(), m.delivered_at.is_none(), m.display_name.to_lowercase()));
        out
    }

    fn peer_name(&self, peer: &str) -> String {
        if let Some(name) = self.routes.lock().ok().and_then(|r| r.info(peer).map(|p| p.display_name)) {
            return name;
        }
        if let Some(k) = self.store.known_peer(peer) {
            return k.display_name;
        }
        format!("Peer {}", &peer[..peer.len().min(6)])
    }

    fn on_call_signal(self: &Arc<Self>, src: String, sig: CallSignal) {
        match sig {
            CallSignal::Invite { session_id, salt, ptt } => self.on_invite(src, session_id, &salt, ptt, None),
            CallSignal::GroupInvite { session_id, salt, ptt, group_id } => {
                self.on_invite(src, session_id, &salt, ptt, Some(group_id))
            }
            CallSignal::Accept { session_id } => {
                let joined = match self.call.lock() {
                    Ok(mut c) => match c.as_mut() {
                        Some(s) => {
                            let first = s.connected_at.is_none();
                            match s.leg_mut(&src, session_id) {
                                Some(l) if l.phase == Phase::RingingOut && l.cipher.is_some() => {
                                    let now = Instant::now();
                                    l.phase = Phase::Connected;
                                    l.last_rx = Some(now);
                                    let slot = l.slot;
                                    if first {
                                        s.connected_at = Some(now);
                                    }
                                    Some((first, slot, s.mode, s.host_id.clone(), s.group_id.clone(), s.host))
                                }
                                _ => None,
                            }
                        }
                        None => None,
                    },
                    Err(_) => None,
                };
                if let Some((first, slot, mode, host_id, group, host)) = joined {
                    if first {
                        self.start_media();
                        self.handler.on_call_state_changed(host_id, CallState::Connected, mode, group);
                    } else {
                        self.audio.stats.reset_stream(slot as usize);
                    }
                    if host {
                        self.send_roster();
                    }
                }
            }
            CallSignal::Ringing { session_id } => self.remote_ringing(&src, session_id),
            CallSignal::Reject { session_id } => self.end_leg(&src, session_id, CallState::Rejected, EndCause::Remote),
            CallSignal::End { session_id } => self.end_leg(&src, session_id, CallState::Ended, EndCause::Remote),
            CallSignal::PttStart { session_id } | CallSignal::PttStop { session_id } => {
                let talking = matches!(sig, CallSignal::PttStart { .. });
                // The host passes it on, so every member sees who talks.
                let relay = self.call.lock().ok().and_then(|mut c| {
                    let s = c.as_mut()?;
                    s.leg_mut(&src, session_id)?;
                    Some(if s.host {
                        s.connected().filter(|l| l.peer_id != src).map(|l| (l.peer_id.clone(), l.session_id)).collect()
                    } else {
                        Vec::new()
                    })
                });
                let Some(relay) = relay else { return };
                for (peer, sid) in relay {
                    self.spawn_secure(
                        peer,
                        SecurePayload::Signal(CallSignal::Talking { session_id: sid, peer_id: src.clone(), talking }),
                    );
                }
                self.handler.on_remote_ptt(src, talking);
            }
            CallSignal::Roster { session_id, members } => {
                let members: Vec<String> =
                    members.into_iter().filter(|m| valid_peer_id(m)).take(MAX_STREAMS + 1).collect();
                let ok = self.call.lock().ok().is_some_and(|mut c| match c.as_mut() {
                    Some(s) if !s.host && s.group_id.is_some() && s.legs.iter().any(|l| l.peer_id == src && l.session_id == session_id) => {
                        s.roster = members.clone();
                        true
                    }
                    _ => false,
                });
                if ok {
                    self.handler.on_call_participants(members);
                }
            }
            CallSignal::Talking { session_id, peer_id, talking } => {
                let ok = valid_peer_id(&peer_id)
                    && self.call.lock().ok().is_some_and(|mut c| {
                        c.as_mut().is_some_and(|s| !s.host && s.leg_mut(&src, session_id).is_some())
                    });
                if ok {
                    self.handler.on_remote_ptt(peer_id, talking);
                }
            }
        }
    }

    /// An invitation to a call (`group` set for a group call hosted by `src`).
    fn on_invite(self: &Arc<Self>, src: String, session_id: u32, salt: &[u8], ptt: bool, group: Option<String>) {
        let mode = if ptt { CallMode::PushToTalk } else { CallMode::FullDuplex };
        // A group call comes from a fellow member of a group this device is in; being in the
        // group is consent, so trusted-only mode doesn't apply to it.
        if let Some(g) = &group {
            let member = self.groups.lock().ok().is_some_and(|gs| {
                gs.get(g).is_some_and(|x| !x.left && x.is_member(&src) && x.is_member(&self.id))
            });
            if !member {
                self.spawn_secure(src, SecurePayload::Signal(CallSignal::Reject { session_id }));
                return;
            }
        }
        // Trusted-only mode refuses strangers; repeated invites are declined, not ignored, so the
        // caller sees "declined" instead of ringing into the void.
        let stranger = group.is_none() && self.guard.trusted_only() && !self.guard.is_trusted(&src);
        if stranger || !self.guard.allow_call_invite(&src, self.now_ms()) {
            self.spawn_secure(src, SecurePayload::Signal(CallSignal::Reject { session_id }));
            return;
        }
        let (path, peer_ip) = self.routes.lock().map(|r| (path_in(&r, &src), r.ip_of(&src))).unwrap_or((None, None));
        let transport = self.transport_label(path);
        let keepalive = self.sends_keepalive(&src);
        let hh = self.crypto.handshake_hash(&src);
        let salt: Option<[u8; 32]> = salt.try_into().ok();
        let accepted = match (self.call.lock(), path, hh, salt) {
            (Ok(mut c), Some(path), Some(hh), Some(salt)) if c.is_none() => {
                let mut leg = Leg::new(src.clone(), 0, Phase::RingingIn, session_id, peer_ip, Some(path), transport, keepalive);
                leg.cipher = Some(Arc::new(VoiceCipher::derive(&hh, &salt, &self.id, &src)));
                *c = Some(CallSession {
                    call_id: u64::from_be_bytes(random_bytes::<8>()),
                    mode,
                    outgoing: false,
                    group_id: group.clone(),
                    host: false,
                    host_id: src.clone(),
                    roster: Vec::new(),
                    connected_at: None,
                    tx_task: None,
                    legs: vec![leg],
                    ringing_shown: false,
                });
                true
            }
            _ => false,
        };
        if accepted {
            // Tells the caller to play its ringback tone.
            self.spawn_secure(src.clone(), SecurePayload::Signal(CallSignal::Ringing { session_id }));
            self.handler.on_call_state_changed(src, CallState::RingingIncoming, mode, group);
        } else {
            // Busy (or not callable): decline automatically but keep a "missed call" entry.
            self.spawn_secure(src.clone(), SecurePayload::Signal(CallSignal::Reject { session_id }));
            self.record_call(&src, false, mode, CallOutcome::Missed, 0, group.as_deref());
        }
    }

    /// A callee of our outgoing call is ringing: tells the UI once, while still unanswered.
    fn remote_ringing(&self, peer: &str, sid: u32) {
        let show = match self.call.lock() {
            Ok(mut c) => match c.as_mut() {
                Some(s) => {
                    let unanswered = s.connected_at.is_none();
                    match s.leg_mut(peer, sid) {
                        Some(l) if l.phase == Phase::RingingOut && !l.remote_ringing => {
                            l.remote_ringing = true;
                            if unanswered && !s.ringing_shown {
                                s.ringing_shown = true;
                                Some((s.host_id.clone(), s.mode, s.group_id.clone()))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    }
                }
                None => None,
            },
            Err(_) => None,
        };
        if let Some((host, mode, group)) = show {
            self.handler.on_call_state_changed(host, CallState::RingingRemote, mode, group);
        }
    }

    fn start_media(self: &Arc<Self>) {
        let udp = self.udp.get().cloned();
        let Some((streams, host, ptt_mode, call_id)) = self
            .call
            .lock()
            .ok()
            .and_then(|c| c.as_ref().map(|s| (s.legs.len(), s.host, s.mode == CallMode::PushToTalk, s.call_id)))
        else {
            return;
        };
        if !self.audio.activate_streams(streams, host) {
            return;
        }
        self.ptt_tx.store(false, Ordering::Relaxed);
        self.muted.store(false, Ordering::Relaxed);
        let me = self.clone();
        let task = self.rt.spawn(async move {
            voice_tx_loop(me, udp, call_id, ptt_mode, host).await;
        });
        match self.call.lock() {
            Ok(mut c) => match c.as_mut().filter(|s| s.call_id == call_id) {
                Some(s) => s.tx_task = Some(task),
                None => task.abort(),
            },
            Err(_) => task.abort(),
        }
    }

    /// How voice reaches `peer` now.
    fn voice_path(&self, peer: &str) -> Option<VoicePath> {
        self.routes.lock().ok().and_then(|r| path_in(&r, peer))
    }

    fn transport_label(&self, path: Option<VoicePath>) -> String {
        match path {
            Some(VoicePath::Ble(link)) if self.links.ble_slow(link) => "Bluetooth Long Range".into(),
            Some(VoicePath::Ble(_)) => "Bluetooth".into(),
            Some(VoicePath::Udp(_)) => "Wi-Fi".into(),
            Some(VoicePath::RelayUdp(_, hops)) => format!("Wi-Fi · {hops} hops"),
            Some(VoicePath::RelayBle(_, hops)) => format!("Bluetooth · {hops} hops"),
            None => "Reconnecting".into(),
        }
    }

    /// One received voice packet (header, sealed Opus frame, tag): played if it belongs to a
    /// connected leg of the call and came from its peer. True when it did.
    fn on_voice(&self, from: VoiceFrom, buf: &mut [u8]) -> bool {
        let n = buf.len();
        if n <= VOICE_HEADER + TAG_LEN || n > VOICE_HEADER + MAX_OPUS_BYTES + TAG_LEN {
            return false;
        }
        let mut header = [0u8; VOICE_HEADER];
        header.copy_from_slice(&buf[..VOICE_HEADER]);
        let sid = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let seq = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
        let leg = self.call.lock().ok().and_then(|c| {
            c.as_ref()?
                .legs
                .iter()
                .find(|l| {
                    l.phase == Phase::Connected
                        && l.session_id == sid
                        && match from {
                            VoiceFrom::Udp(ip) => l.peer_ip == Some(ip),
                            VoiceFrom::Link(p) | VoiceFrom::Relay(p) => l.peer_id == p,
                        }
                })
                .and_then(|l| Some((l.cipher.clone()?, l.slot)))
        });
        let Some((cipher, slot)) = leg else { return false };
        if let Some(len) = cipher.open(&header, seq, &mut buf[VOICE_HEADER..]) {
            if len > 0 {
                self.audio.push_stream_packet(slot, seq, &buf[VOICE_HEADER..VOICE_HEADER + len]);
            }
            if let Ok(mut c) = self.call.lock() {
                if let Some(l) = c.as_mut().and_then(|s| s.legs.iter_mut().find(|l| l.session_id == sid)) {
                    l.last_rx = Some(Instant::now());
                }
            }
        }
        true
    }

    /// A relayed voice packet: ours to play, or to pass on towards its destination.
    fn on_relay(&self, buf: &[u8]) {
        let Some(rv) = RelayedVoice::parse(buf) else { return };
        if rv.dst == self.id {
            let mut pkt = [0u8; VOICE_HEADER + MAX_OPUS_BYTES + TAG_LEN];
            let n = rv.packet.len();
            if n <= pkt.len() {
                pkt[..n].copy_from_slice(rv.packet);
                self.on_voice(VoiceFrom::Relay(&rv.src), &mut pkt[..n]);
            }
            return;
        }
        if rv.ttl == 0
            || rv.src == self.id
            || self.guard.is_blocked(&rv.src)
            || !self.guard.allow_voice_relay(&rv.src, self.now_ms())
        {
            return;
        }
        let hop = self.routes.lock().ok().and_then(|r| {
            r.next_hop(&rv.dst)
                .filter(|(id, _)| r.app_of(id).is_some_and(understands_groups) && !r.is_slow(&rv.dst))
                .map(|(_, l)| l)
        });
        let mut out = buf.to_vec();
        out[1] = rv.ttl.min(MAX_VOICE_HOPS) - 1;
        match hop {
            Some(LinkTarget::Tcp(a)) => {
                if let Some(u) = self.udp.get() {
                    let _ = u.try_send_to(&out, a);
                }
            }
            Some(LinkTarget::Ble(link)) => {
                if let Some(frame) = transport::encode_wire(&Wire::VoiceRelay(vec![serde_bytes::ByteBuf::from(out)])) {
                    self.links.send_ble_voice(link, &frame);
                }
            }
            _ => {}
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
        // What carries the connected legs (or, while ringing, every leg).
        let legs: Vec<&Leg> =
            if s.connected().next().is_some() { s.connected().collect() } else { s.legs.iter().collect() };
        let mut transports: Vec<&str> = Vec::new();
        for l in legs {
            if !transports.contains(&l.transport.as_str()) {
                transports.push(&l.transport);
            }
        }
        Some(CallStats {
            peer_id: s.host_id.clone(),
            mode: s.mode,
            duration_secs: duration.as_secs() as u32,
            packet_loss_pct: st.loss_pct(),
            bitrate_kbps: if secs > 0.5 { rx_bytes * 8.0 / secs / 1000.0 } else { 0.0 },
            buffer_ms: st.buffer_frames.load(Ordering::Relaxed) * 20,
            packets_sent: st.tx_packets.load(Ordering::Relaxed),
            packets_received: st.rx_packets.load(Ordering::Relaxed),
            transmitting: s.connected_at.is_some() && self.transmitting(s.mode == CallMode::PushToTalk),
            muted: self.muted.load(Ordering::Relaxed),
            transport: transports.join(", "),
            group_id: s.group_id.clone(),
            participants: s.participants(&self.id),
        })
    }
}

// -------------------------------------------------------------------------
// Runtime tasks
// -------------------------------------------------------------------------

/// What became of a group message here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GroupOutcome {
    Done,
    /// Not in the group, or its key isn't here (yet).
    Closed,
    /// It doesn't open with its key, or isn't signed by its sender.
    Rubbish,
}

/// Whether `src` really signed this broadcast.
fn signed_by(src: &str, b: &BroadcastMsg) -> bool {
    verify_broadcast(src, &b.ed_pub, &b.sig, &b.message_id, &b.sender_name, &b.text, b.ts)
}

/// The id a broadcast or group message is carried under, the same on every device.
fn carry_id(env: &Envelope) -> Option<carry::Id> {
    match &env.body {
        Body::Broadcast(b) => Uuid::parse_str(&b.message_id).ok().map(|u| *u.as_bytes()),
        Body::Group(_) => env.id.as_slice().try_into().ok(),
        _ => None,
    }
}

/// What a group voice message part's signature covers in place of text.
fn clip_digest(cp: &ClipPart) -> String {
    digest_hex("clip", &rmp_serde::to_vec(cp).unwrap_or_default())
}

/// The messages that mail ids belong to ("<message id>" or "<message id>:<part>").
fn message_ids_of(mail_ids: &[String]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for m in mail_ids {
        let id = m.split(':').next().unwrap_or_default().to_string();
        if !id.is_empty() && !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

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
            Wire::Bye { .. } | Wire::Voice(_) | Wire::VoiceRelay(_) => {}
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
                Ok(Some(Wire::VoiceRelay(packets))) => {
                    // Voice passing through: its own allowance per source, checked in on_relay.
                    let Some(p) = peer.clone() else { break 'link };
                    if let Ok(mut r) = inner.routes.lock() {
                        r.touch_direct(&p, false, Instant::now());
                    }
                    for pkt in packets.into_iter().take(MAX_VOICE_PER_FRAME) {
                        inner.on_relay(&pkt);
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
                inner.send_held(now);
                inner.links.radios.pump(now);
            }
        }
    }
}

fn random_id() -> u32 {
    u32::from_le_bytes(random_bytes::<4>())
}

/// The value of `SETTING_SOS`: id, when it began, where.
fn parse_sos(value: &str) -> Option<(u32, u64, Option<SharedLocation>)> {
    let mut f = value.split(';');
    let (id, epoch) = (f.next()?.parse().ok()?, f.next()?.parse().ok()?);
    let mut location = || {
        let (latitude, longitude) = (f.next()?.parse().ok()?, f.next()?.parse().ok()?);
        crate::location::valid(latitude, longitude)
            .then(|| SharedLocation { latitude, longitude, accuracy_m: f.next().and_then(|a| a.parse().ok()) })
    };
    let location = location();
    Some((id, epoch, location))
}

/// Repeats and ends alerts. Sleeps while there are none.
async fn alerts_loop(inner: Arc<Inner>) {
    loop {
        let trusted = inner.guard.trusted_peers();
        let (out, pause) = match inner.alerts.lock() {
            Ok(mut a) => (a.tick(Instant::now(), &trusted, &|p| inner.reach(p)), a.pause()),
            Err(_) => return,
        };
        inner.carry_out(out);
        match pause {
            Some(d) => {
                tokio::select! {
                    _ = sleep(d) => {}
                    _ = inner.alert_kick.notified() => {}
                }
            }
            None => inner.alert_kick.notified().await,
        }
    }
}

async fn maintenance_loop(inner: Arc<Inner>) {
    let mut interval_rx = inner.interval_watch();
    let mut next = tokio::time::Instant::now() + inner.beacon_interval();
    loop {
        tokio::select! {
            // At a set time: counting anew after every kick, a busy device never got here.
            _ = sleep_until(next) => {
                inner.tick();
                next = tokio::time::Instant::now() + inner.beacon_interval();
            }
            _ = inner.outbox_kick.notified() => inner.run_outbox(),
            r = interval_rx.changed() => {
                if r.is_err() {
                    return;
                }
                next = next.min(tokio::time::Instant::now() + inner.beacon_interval());
            }
        }
    }
}

/// How voice reaches `peer` in `r`: UDP while IP is how we reach it, else its Bluetooth link
/// when the peer can take voice there (0.6.0+), else through relays (up to 3 hops over Wi-Fi
/// and Bluetooth, every device on 0.7.0+). None for LoRa, slow routes and older devices.
fn path_in(r: &RoutingTable, peer: &str) -> Option<VoicePath> {
    match r.direct_link(peer) {
        Some(LinkTarget::Tcp(a)) => Some(VoicePath::Udp(a)),
        Some(LinkTarget::Ble(link)) if r.app_of(peer).is_some_and(crate::mesh::understands_ble_voice) => {
            Some(VoicePath::Ble(link))
        }
        Some(_) => None,
        None if r.relay_call(peer) == RelayCall::Ok => {
            let hops = r.hops_of(peer).unwrap_or(2);
            match r.next_hop(peer)? {
                (_, LinkTarget::Tcp(a)) => Some(VoicePath::RelayUdp(a, hops)),
                (_, LinkTarget::Ble(link)) => Some(VoicePath::RelayBle(link, hops)),
                _ => None,
            }
        }
        None => None,
    }
}

/// A connected leg as the transmitter sees it: peer, session id, audio slot, cipher, when it was
/// last heard, and whether it sends keepalives.
type LegSnapshot = (String, u32, usize, Arc<VoiceCipher>, Option<Instant>, bool);

/// The sending side of one leg.
struct LegTx {
    peer: String,
    sid: u32,
    slot: usize,
    cipher: Arc<VoiceCipher>,
    enc: VoiceEncoder,
    seq: u32,
    path: Option<VoicePath>,
    bitrate: i32,
    last_drop: Option<Instant>,
    batch: Vec<serde_bytes::ByteBuf>,
    lost_since: Option<Instant>,
    last_sent: Instant,
    keepalive: bool,
    /// Sent a frame this tick (a pause flushes a half-full batch).
    sent_now: bool,
}

impl LegTx {
    fn slow(&self, inner: &Inner) -> bool {
        match self.path.and_then(VoicePath::ble_link) {
            Some(link) => inner.links.ble_slow(link) || self.last_drop.is_some_and(|t| t.elapsed() < SLOW_HOLD),
            None => false,
        }
    }

    /// Encodes, seals and sends one frame of `pcm` on this leg's path.
    fn send(&mut self, inner: &Inner, udp: &Option<Arc<UdpSocket>>, pcm: &[i16; FRAME_SAMPLES], buf: &mut [u8]) {
        let Some(path) = self.path else { return };
        let off = if path.relayed() { RELAY_HEADER } else { 0 };
        let body = off + VOICE_HEADER;
        let Some(n) = self.enc.encode(pcm, &mut buf[body..body + MAX_OPUS_BYTES]) else { return };
        let mut header = [0u8; VOICE_HEADER];
        header[..4].copy_from_slice(&self.sid.to_be_bytes());
        header[4..8].copy_from_slice(&self.seq.to_be_bytes());
        header[8..].copy_from_slice(&self.seq.wrapping_mul(FRAME_SAMPLES as u32).to_be_bytes());
        let Some(sealed) = self.cipher.seal(&header, self.seq, &mut buf[body..], n) else { return };
        buf[off..body].copy_from_slice(&header);
        if off > 0 {
            let Some(h) = RelayedVoice::header(MAX_VOICE_HOPS, &self.peer, &inner.id) else { return };
            buf[..RELAY_HEADER].copy_from_slice(&h);
        }
        let packet = &buf[..body + sealed];
        self.seq = self.seq.wrapping_add(1);
        self.last_sent = Instant::now();
        self.sent_now = true;
        match path {
            VoicePath::Udp(addr) | VoicePath::RelayUdp(addr, _) => {
                if let Some(u) = udp {
                    if u.try_send_to(packet, addr).is_ok() {
                        inner.audio.stats.tx_packets.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            VoicePath::Ble(link) | VoicePath::RelayBle(link, _) => {
                let slow = self.slow(inner);
                self.batch.push(serde_bytes::ByteBuf::from(packet.to_vec()));
                if self.batch.len() >= if slow { 2 } else { 1 }
                    && !send_voice_frame(inner, link, path.relayed(), &mut self.batch)
                {
                    self.last_drop = Some(Instant::now());
                }
            }
        }
    }

    /// A pause (talk button released, mic muted) sends what is left of a pair at once.
    fn flush(&mut self, inner: &Inner) {
        if self.batch.is_empty() {
            return;
        }
        match self.path {
            Some(p @ (VoicePath::Ble(link) | VoicePath::RelayBle(link, _))) => {
                send_voice_frame(inner, link, p.relayed(), &mut self.batch);
            }
            _ => self.batch.clear(),
        }
    }
}

/// 20 ms voice transmitter. Only runs while a call is connected.
///
/// Voice follows the route of each leg, looked up every 200 ms: UDP while IP reaches the peer,
/// else its Bluetooth link, else relays, so a call carries on as routes change. Over Bluetooth
/// and relays it uses a lower bitrate, and on a slow link (Long Range, or a voice queue that
/// overflowed) a lower one still with two packets per frame. A leg with no path, or (0.7.0+
/// peers) with nothing heard, for CALL_PATH_GRACE ends.
///
/// The host of a group call sends each member its own mix: its microphone plus every other
/// member's voice.
async fn voice_tx_loop(inner: Arc<Inner>, udp: Option<Arc<UdpSocket>>, call_id: u64, ptt_mode: bool, host: bool) {
    let mut ticker = interval(Duration::from_millis(20));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut ticks: u32 = 0;
    let mut legs: Vec<LegTx> = Vec::new();
    let mut realtime: HashSet<u32> = HashSet::new();
    let mut mic = [0i16; FRAME_SAMPLES];
    let silence = [0i16; FRAME_SAMPLES];
    let mut decoded = [[0i16; FRAME_SAMPLES]; MAX_STREAMS];
    let mut live = [false; MAX_STREAMS];
    let mut buf = [0u8; RELAY_HEADER + VOICE_HEADER + MAX_OPUS_BYTES + TAG_LEN];
    loop {
        ticker.tick().await;
        if ticks.is_multiple_of(PATH_CHECK_TICKS) {
            let snapshot: Vec<LegSnapshot> = match inner.call.lock() {
                Ok(c) => match c.as_ref().filter(|s| s.call_id == call_id) {
                    Some(s) => s
                        .connected()
                        .filter_map(|l| {
                            Some((l.peer_id.clone(), l.session_id, l.slot as usize, l.cipher.clone()?, l.last_rx, l.keepalive))
                        })
                        .collect(),
                    None => return,
                },
                Err(_) => return,
            };
            legs.retain(|t| snapshot.iter().any(|x| x.1 == t.sid));
            for (peer, sid, slot, cipher, _, keepalive) in &snapshot {
                if legs.iter().any(|t| t.sid == *sid) {
                    continue;
                }
                let Some(enc) = VoiceEncoder::new() else {
                    eprintln!("[terralink] opus encoder unavailable");
                    continue;
                };
                legs.push(LegTx {
                    peer: peer.clone(),
                    sid: *sid,
                    slot: *slot,
                    cipher: cipher.clone(),
                    enc,
                    seq: 0,
                    path: None,
                    bitrate: OPUS_BITRATE,
                    last_drop: None,
                    batch: Vec::new(),
                    lost_since: None,
                    last_sent: Instant::now(),
                    keepalive: *keepalive,
                    sent_now: false,
                });
            }
            let mut ended = Vec::new();
            let mut want_rt = HashSet::new();
            for t in legs.iter_mut() {
                let now_path = inner.voice_path(&t.peer);
                if now_path != t.path {
                    t.batch.clear();
                    t.path = now_path;
                }
                if let Some(link) = t.path.and_then(VoicePath::ble_link) {
                    want_rt.insert(link);
                }
                let peer_ip = inner.routes.lock().ok().and_then(|r| r.ip_of(&t.peer));
                let transport = inner.transport_label(t.path);
                if let Ok(mut c) = inner.call.lock() {
                    if let Some(l) = c.as_mut().filter(|s| s.call_id == call_id).and_then(|s| s.leg_mut(&t.peer, t.sid)) {
                        l.path = t.path;
                        l.transport = transport;
                        if peer_ip.is_some() {
                            l.peer_ip = peer_ip;
                        }
                    }
                }
                let heard = snapshot.iter().find(|x| x.1 == t.sid).and_then(|x| x.4);
                let silent = t.keepalive && heard.is_some_and(|h| h.elapsed() >= CALL_PATH_GRACE);
                if t.path.is_some() {
                    t.lost_since = None;
                }
                let no_path = t.path.is_none() && t.lost_since.get_or_insert_with(Instant::now).elapsed() >= CALL_PATH_GRACE;
                if no_path || silent {
                    ended.push((t.peer.clone(), t.sid));
                }
            }
            for link in want_rt.difference(&realtime) {
                inner.links.set_ble_realtime(*link, true);
            }
            for link in realtime.difference(&want_rt) {
                inner.links.set_ble_realtime(*link, false);
            }
            realtime = want_rt;
            for (peer, sid) in ended {
                legs.retain(|t| t.sid != sid);
                inner.spawn_secure(peer.clone(), SecurePayload::Signal(CallSignal::End { session_id: sid }));
                inner.end_leg(&peer, sid, CallState::Ended, EndCause::Lost);
            }
            let alive = inner.call.lock().ok().is_some_and(|c| c.as_ref().is_some_and(|s| s.call_id == call_id));
            if !alive {
                for link in &realtime {
                    inner.links.set_ble_realtime(*link, false);
                }
                return;
            }
        }
        ticks = ticks.wrapping_add(1);
        for t in legs.iter_mut() {
            t.sent_now = false;
            let slow = t.slow(&inner);
            let want = match t.path {
                Some(VoicePath::Ble(_) | VoicePath::RelayBle(..)) if slow => BLE_SLOW_BITRATE,
                Some(VoicePath::Ble(_) | VoicePath::RelayBle(..) | VoicePath::RelayUdp(..)) => BLE_BITRATE,
                _ => OPUS_BITRATE,
            };
            if want != t.bitrate && t.enc.set_bitrate(want) {
                t.bitrate = want;
            }
        }
        let slots: Vec<usize> = legs.iter().map(|t| t.slot).collect();
        loop {
            let have_mic = inner.audio.pop_capture_frame(&mut mic);
            let mut have_decoded = false;
            if host {
                for &slot in &slots {
                    live[slot] = false;
                    if inner.audio.pop_decoded(slot, &mut decoded[slot]) {
                        have_decoded = true;
                        live[slot] = decoded[slot].iter().any(|s| *s != 0);
                    }
                }
            }
            if !have_mic && !have_decoded {
                break;
            }
            let talking = have_mic && inner.transmitting(ptt_mode);
            for t in legs.iter_mut() {
                let mut pcm = if talking { mic } else { silence };
                let mut voice = talking;
                if host {
                    for &o in slots.iter().filter(|o| **o != t.slot) {
                        if live[o] {
                            mix_into(&mut pcm, &decoded[o]);
                            voice = true;
                        }
                    }
                }
                if voice {
                    t.send(&inner, &udp, &pcm, &mut buf);
                }
            }
        }
        let paused = !inner.transmitting(ptt_mode);
        for t in legs.iter_mut() {
            if !t.sent_now {
                if paused {
                    t.flush(&inner);
                }
                if t.keepalive && t.last_sent.elapsed() >= KEEPALIVE {
                    t.send(&inner, &udp, &silence, &mut buf);
                    t.flush(&inner);
                }
            }
        }
    }
}

/// Sends the batched voice packets as one frame on a Bluetooth link: `Wire::Voice`, or
/// `Wire::VoiceRelay` when they are relayed. False when the platform's voice queue was full.
fn send_voice_frame(inner: &Inner, link: u32, relayed: bool, batch: &mut Vec<serde_bytes::ByteBuf>) -> bool {
    let count = batch.len() as u64;
    let packets = std::mem::take(batch);
    let wire = if relayed { Wire::VoiceRelay(packets) } else { Wire::Voice(packets) };
    let Some(frame) = transport::encode_wire(&wire) else { return false };
    let ok = inner.links.send_ble_voice(link, &frame);
    if ok {
        inner.audio.stats.tx_packets.fetch_add(count, Ordering::Relaxed);
    }
    ok
}

/// Receives voice packets over UDP: for this device's call, or relayed ones to play or pass on.
/// Sleeps in the kernel when idle (no timers).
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
        // A direct packet is tried first: a session id of an older peer may start with the magic.
        let first = buf[0];
        let mut copy = [0u8; RELAY_HEADER + VOICE_HEADER + MAX_OPUS_BYTES + TAG_LEN];
        let keep = n <= copy.len() && first == RELAY_MAGIC;
        if keep {
            copy[..n].copy_from_slice(&buf[..n]);
        }
        if !inner.on_voice(VoiceFrom::Udp(src.ip()), &mut buf[..n]) && keep {
            inner.on_relay(&copy[..n]);
        }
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

/// The counts of a group message that was just sent; None in a group without anyone else.
fn no_receipts_yet(members: &[String]) -> Option<GroupReceipts> {
    (!members.is_empty()).then_some(GroupReceipts { members: members.len() as u32, delivered: 0, read: 0 })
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
            voice: false,
            held: false,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{broadcast_signing_input, Identity};

    struct Quiet;
    impl NodeEventHandler for Quiet {
        fn on_peer_upserted(&self, _: PeerInfo) {}
        fn on_peer_lost(&self, _: String) {}
        fn on_message_received(&self, _: ChatMessage) {}
        fn on_message_status(&self, _: String, _: DeliveryStatus) {}
        fn on_group_receipts(&self, _: String, _: GroupReceipts) {}
        fn on_call_state_changed(&self, _: String, _: CallState, _: CallMode, _: Option<String>) {}
        fn on_remote_ptt(&self, _: String, _: bool) {}
        fn on_call_participants(&self, _: Vec<String>) {}
        fn on_group_updated(&self, _: GroupInfo) {}
        fn on_group_removed(&self, _: String) {}
        fn on_alert(&self, _: LoudAlert) {}
        fn on_ring_state(&self, _: String, _: AlertState) {}
        fn on_sos_changed(&self) {}
    }

    fn node(name: &str) -> Node {
        node_on(name, "1.2.0")
    }

    fn node_on(name: &str, app: &str) -> Node {
        let dir = std::env::temp_dir().join(format!("tl-node-{name}-{}", Uuid::new_v4()));
        let config = NodeConfig {
            display_name: name.into(),
            storage_dir: dir.to_string_lossy().into_owned(),
            listen_port: 0,
            beacon_interval_secs: 2,
            enable_discovery: false,
            device_brand: String::new(),
            device_model: String::new(),
            os_version: String::new(),
            app_version: app.into(),
        };
        Node::start(config, Arc::new(Quiet)).expect("node start")
    }

    fn until(what: &str, mut f: impl FnMut() -> bool) {
        for _ in 0..200 {
            if f() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("timed out waiting for: {what}");
    }

    #[test]
    fn group_receipts_go_again_when_the_sender_lost_its_keys() {
        let (a, b) = (node_on("KeyAlpha", "1.3.0"), node_on("KeyBravo", "1.3.0"));
        b.register_external_peer("127.0.0.1", a.port()).unwrap();
        until("they meet", || a.inner.routes.lock().unwrap().contains(b.peer_id()));
        a.set_peer_trusted(b.peer_id(), true).unwrap();
        let gid = a.create_group("Keys", &[b.peer_id().to_string()]).unwrap().group_id;
        until("B joins", || b.group_info(&gid).is_some_and(|g| g.members.len() == 2));
        std::thread::sleep(Duration::from_millis(300));
        let id = a.send_group_message(&gid, "hello").unwrap();
        until("B has it", || b.inner.store.message_exists(&id));
        // As after a crash: A starts anew, and B doesn't know yet.
        a.inner.crypto.drop_session(b.peer_id());
        assert!(b.inner.crypto.has_session(a.peer_id()));
        let delivered = || a.inner.store.message(&id).unwrap().receipts.unwrap().delivered;
        assert_eq!(delivered(), 0);
        let started = Instant::now();
        while delivered() == 0 {
            assert!(started.elapsed() < Duration::from_secs(20), "the receipt was lost");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// `who`'s broadcast sent at `ts`, as another device would bring it.
    fn brought(who: &Identity, text: &str, ts: u64) -> (carry::Id, CarriedItem) {
        let id = Uuid::new_v4();
        let message_id = id.to_string();
        let sig = who.sign(&broadcast_signing_input(&message_id, "Far", text, ts)).to_vec();
        let b = BroadcastMsg { message_id, sender_name: "Far".into(), text: text.into(), ts, ed_pub: who.ed_public.to_vec(), sig };
        let body = rmp_serde::to_vec(&Body::Broadcast(b)).unwrap();
        (*id.as_bytes(), CarriedItem { id: id.as_bytes().to_vec(), src: who.peer_id.clone(), left: u32::MAX, body })
    }

    #[test]
    fn only_real_and_recent_broadcasts_are_taken_from_a_carrier() {
        let n = node("CarryCheck");
        let i = &n.inner;
        let (who, other) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        let carrier = other.peer_id.clone();
        let now = now_epoch();
        let shown = |text: &str| n.history(None, 50).iter().any(|m| m.text == text);

        let (id, item) = brought(&who, "two hours ago", now - 7200);
        assert!(i.take_carried(&carrier, id, item.clone()));
        let m = n.history(None, 50).pop().unwrap();
        assert_eq!((m.text.as_str(), m.timestamp_epoch, m.sender_id), ("two hours ago", now - 7200, who.peer_id.clone()));
        // However long the carrier says, it isn't carried for more than the usual time.
        let kept = i.store.carry_get(&[id], 1 << 20, now).pop().unwrap();
        assert!(kept.expires <= now_epoch() + carry::KEEP_BROADCAST_SECS);
        assert_eq!(kept.body.as_ref(), Some(&item.body), "passed on as it came");

        let (id, item) = brought(&who, "yesterday", now - 24 * 3600);
        assert!(!i.take_carried(&carrier, id, item));
        let (id, item) = brought(&who, "someone else's name", now);
        assert!(!i.take_carried(&carrier, id, CarriedItem { src: other.peer_id.clone(), ..item.clone() }));
        assert!(!i.take_carried(&carrier, [9; 16], item), "under another id");
        let (id, mut item) = brought(&who, "changed on the way", now);
        let at = item.body.windows(7).position(|w| w == b"changed").unwrap();
        item.body[at] = b'C';
        assert!(!i.take_carried(&carrier, id, item));
        assert!(!i.take_carried(&carrier, id, CarriedItem { id: id.to_vec(), src: who.peer_id.clone(), left: 60, body: vec![1, 2, 3] }));
        for t in ["yesterday", "someone else's name", "changed on the way", "Changed on the way"] {
            assert!(!shown(t), "{t}");
        }
        assert!(i.store.carry_unknown(&[id]).len() == 1, "the real one can still come");

        // Blocked people's messages are carried for others, not shown.
        let blocked = Identity::generate().unwrap();
        n.set_peer_blocked(&blocked.peer_id, true).unwrap();
        let (id, item) = brought(&blocked, "from someone blocked", now);
        assert!(i.take_carried(&carrier, id, item));
        assert!(!shown("from someone blocked") && i.store.carry_list(now).contains(&id));
        // A sender can't alarm people without end.
        let noisy = Identity::generate().unwrap();
        for k in 0..60 {
            let (id, item) = brought(&noisy, &format!("noise {k}"), now);
            assert!(i.take_carried(&carrier, id, item));
        }
        let noise = n.history(None, 500).iter().filter(|m| m.sender_id == noisy.peer_id).count();
        assert_eq!(noise as i64, carry::MAX_SHOWN_PER_SOURCE);
        // Nothing is taken that wasn't asked for.
        let (id, item) = brought(&who, "unasked", now);
        i.on_carry(carrier, CarryOp::Items { items: vec![item] });
        assert!(!shown("unasked") && i.store.carry_unknown(&[id]).len() == 1);
    }

    /// `who`'s broadcast as it comes over a link, with `ttl` hops left.
    fn flood(who: &Identity, text: &str, ttl: u8) -> Envelope {
        let (_, item) = brought(who, text, now_epoch());
        let body = rmp_serde::from_slice(&item.body).unwrap();
        Envelope { id: random_bytes::<16>().to_vec(), src: who.peer_id.clone(), dst: None, ttl, hops: 0, body }
    }

    #[test]
    fn a_detour_that_comes_first_does_not_stop_a_message() {
        // A line: the sender's side, then A, B and C.
        let (a, b, c) = (node("DetourA"), node("DetourB"), node("DetourC"));
        b.register_external_peer("127.0.0.1", a.port()).unwrap();
        c.register_external_peer("127.0.0.1", b.port()).unwrap();
        let near = |x: &Node, y: &Node| x.inner.routes.lock().unwrap().direct_link(y.peer_id()).is_some();
        until("they meet", || near(&a, &b) && near(&b, &a) && near(&b, &c) && near(&c, &b));
        let (who, relay) = (Identity::generate().unwrap(), Identity::generate().unwrap().peer_id);
        let shown = |n: &Node| n.history(None, 50).iter().filter(|m| m.sender_id == who.peer_id).count();
        let sent = |n: &Node| n.traffic().0;

        // The copy that made a detour can go no further than B.
        let late = flood(&who, "Fire", 2);
        a.inner.handle_envelope(late.clone(), Some(relay.clone()));
        until("B has it", || shown(&b) == 1);
        assert_eq!((sent(&a), sent(&b)), (1, 0));
        // The direct one goes on to C, and nobody sees the message twice.
        a.inner.handle_envelope(Envelope { ttl: 5, ..late.clone() }, Some(relay.clone()));
        until("B passes it on", || sent(&b) == 1);
        until("C has it", || shown(&c) == 1);
        // More copies change nothing, also when they claim more hops than there are.
        for ttl in [1, 4, 5, 200] {
            a.inner.handle_envelope(Envelope { ttl, ..late.clone() }, Some(relay.clone()));
        }
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!((sent(&a), sent(&b), sent(&c)), (2, 1, 0));
        assert_eq!((shown(&a), shown(&b), shown(&c)), (1, 1, 1));

        // What was refused stays refused: a replay under a new id, and one over the sender's limit.
        let replay = Envelope { id: vec![7; 16], ..late };
        let noisy = Identity::generate().unwrap();
        for _ in 0..10 {
            a.inner.handle_envelope(flood(&noisy, "Noise", 1), Some(relay.clone()));
        }
        let over = flood(&noisy, "Too many", 5);
        for env in [replay, over] {
            for ttl in [1, 3, 5] {
                a.inner.handle_envelope(Envelope { ttl, ..env.clone() }, Some(relay.clone()));
            }
        }
        // Nor can a copy change the words.
        let mut changed = flood(&who, "Water", 2);
        a.inner.handle_envelope(changed.clone(), Some(relay.clone()));
        assert_eq!(sent(&a), 3);
        if let Body::Broadcast(m) = &mut changed.body {
            m.text = "Wine".into();
        }
        a.inner.handle_envelope(Envelope { ttl: 5, ..changed }, Some(relay));
        assert_eq!(sent(&a), 3);
    }

    #[test]
    fn a_better_copy_is_not_sent_to_those_who_got_it_too() {
        // Three devices in one room. R brings a copy that made a detour, then a direct one.
        let (a, b, r) = (node("RoomA"), node("RoomB"), node("RoomR"));
        b.register_external_peer("127.0.0.1", a.port()).unwrap();
        r.register_external_peer("127.0.0.1", a.port()).unwrap();
        r.register_external_peer("127.0.0.1", b.port()).unwrap();
        let knows = || a.inner.routes.lock().unwrap().sends_itself(r.peer_id(), b.peer_id(), Instant::now());
        until("A knows that R and B are connected", knows);
        let late = flood(&Identity::generate().unwrap(), "Fire", 2);
        a.inner.handle_envelope(late.clone(), Some(r.peer_id().into()));
        assert_eq!(a.traffic().0, 1, "with nobody else to back it up, A sends it to B");
        a.inner.handle_envelope(Envelope { ttl: 5, ..late }, Some(r.peer_id().into()));
        assert_eq!(a.traffic().0, 1, "B has the direct one from R");
    }

    /// Devices coming and going, and messages, wake the loop that also tells neighbours "I'm here". A
    /// Bluetooth neighbour that doesn't hear it gives the link up.
    #[test]
    fn a_busy_device_still_greets_its_neighbours() {
        let (a, b) = (node("BusyA"), node("BusyB"));
        a.set_beacon_interval(2);
        b.register_external_peer("127.0.0.1", a.port()).unwrap();
        until("they meet", || a.list_peers().iter().any(|p| p.peer_id == b.peer_id()));
        let greeted = || a.inner.links.traffic.announce_bytes.load(Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(300));
        let (before, mut times) = (greeted(), 0);
        let mut last = before;
        for _ in 0..35 {
            a.inner.outbox_kick.notify_one();
            std::thread::sleep(Duration::from_millis(200));
            if greeted() != last {
                last = greeted();
                times += 1;
            }
        }
        assert!((2..=4).contains(&times), "{times} times in 7 s");
    }

    #[test]
    fn a_neighbour_that_restarted_unnoticed_is_told_again() {
        let (a, c) = (node("ToldA"), node("ToldC"));
        a.set_beacon_interval(30);
        c.set_beacon_interval(30);
        c.register_external_peer("127.0.0.1", a.port()).unwrap();
        until("they meet", || a.inner.takes_carried(c.peer_id()) && c.inner.takes_carried(a.peer_id()));
        let id = a.send_broadcast_message("Once").unwrap();
        let id = *Uuid::parse_str(&id).unwrap().as_bytes();
        let has = || c.inner.store.carry_list(now_epoch()).contains(&id);
        until("C has it", has);
        std::thread::sleep(carry::HAVE_GAP);
        // C starts afresh; A still believes C knows what it has.
        c.inner.store.carry_drop(&id);
        assert!(!has() && a.inner.carry_told.lock().unwrap().contains_key(c.peer_id()));
        c.inner.forget_told(a.peer_id());
        c.inner.tell_carried(a.peer_id(), Instant::now());
        until("C has it again", has);
    }

    #[test]
    fn mailbox_devices_that_stay_silent_are_replaced_and_refusals_respected() {
        let (a, b, c) = (node("MailAsk"), node("MailKeep"), node("MailAway"));
        for n in [&b, &c] {
            n.register_external_peer("127.0.0.1", a.port()).unwrap();
        }
        let reaches = |n: &Node, id: &str| n.list_peers().iter().any(|p| p.peer_id == id);
        until("both near", || reaches(&a, b.peer_id()) && reaches(&a, c.peer_id()));
        let hello = a.send_direct_message(c.peer_id(), "hello").unwrap();
        until("hello delivered", || a.inner.store.get_message(&hello).is_some_and(|m| m.status == DeliveryStatus::Delivered));
        c.stop();
        until("C is away", || !reaches(&a, c.peer_id()));

        // B refuses: it is asked once, not at every beat.
        b.set_mailbox_enabled(false);
        a.set_mail_delay_secs(0);
        let id = a.send_direct_message(c.peer_id(), "keep this").unwrap();
        let answer = |id: &str, of: &str| a.inner.store.deposits(id).into_iter().find(|(h, ..)| h == of).map(|(_, d, at)| (d, at));
        until("B refused", || answer(&id, b.peer_id()).is_some_and(|(d, _)| d == Deposit::Refused));
        let first = answer(&id, b.peer_id());
        std::thread::sleep(Duration::from_millis(2500));
        assert_eq!(answer(&id, b.peer_id()), first);

        // Two devices were asked and never answered: B takes it instead once they had their time.
        b.set_mailbox_enabled(true);
        a.set_mail_delay_secs(3600);
        let id = a.send_direct_message(c.peer_id(), "and this").unwrap();
        for silent in ["x", "y"] {
            a.inner.store.note_deposit(&id, silent, now_epoch());
        }
        a.set_mail_delay_secs(0);
        a.inner.outbox_kick.notify_one();
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(answer(&id, b.peer_id()), None, "they may still answer");
        for silent in ["x", "y"] {
            a.inner.store.note_deposit(&id, silent, now_epoch() - MAIL_ANSWER_SECS);
        }
        a.inner.outbox_kick.notify_one();
        until("B holds it", || answer(&id, b.peer_id()).is_some_and(|(d, _)| d == Deposit::Held));
        assert_eq!(a.message_info(&id).unwrap().mailbox_holders, 1);
    }
}
