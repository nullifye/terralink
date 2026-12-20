//! TerraLink core engine (shared by the Android and macOS apps through UniFFI).

mod alerts;
mod antispam;
mod audio;
mod carry;
mod clip;
mod crypto;
mod discovery;
mod groups;
mod labels;
mod location;
mod lora;
mod mesh;
#[doc(hidden)]
pub mod meshtastic;
mod node;
mod packets;
mod quick_share;
mod storage;
mod telemetry;
mod transport;

pub use alerts::{alert_sound, alert_state_label, ActiveSos, AlertKind, AlertPerson, AlertState, LoudAlert};
pub use audio::{AudioPipeline, FRAME_SAMPLES, SAMPLE_RATE};
pub use labels::{BatteryLevel, PeerStatus, RouteKind};
pub use location::{location_from_you, location_preview, split_location, with_location, LocatedText, SharedLocation};
pub use node::Node;
pub use packets::{link_answer_uuid, link_service_uuid, link_write_uuid, LinkPacket, LinkPackets};
pub use quick_share::{
    quick_share_describe, quick_share_max_text, quick_share_service_type, QuickShare, QuickShareAnnouncement, QuickShareBleAdvert, QuickShareBleDevice, QuickShareBluetooth, QuickShareInbox, QuickShareNetwork, QuickShareDevice, QuickShareError, QuickShareEvent,
    QuickShareEvents, QuickShareFile, QuickShareKind, QuickShareOpenFile, QuickShareSlot, QuickShareStorage, QuickShareText,
};

use arc_swap::ArcSwapOption;
use std::sync::{Arc, Mutex};

uniffi::include_scaffolding!("terralink");

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TerraLinkError {
    #[error("Node is already running")]
    AlreadyRunning,
    #[error("Node is not running")]
    NotRunning,
    #[error("Network failure")]
    NetworkFailure,
    #[error("Cryptography failure")]
    CryptoFailure,
    #[error("Audio codec failure")]
    AudioCodecFailure,
    #[error("Storage failure")]
    StorageFailure,
    #[error("Peer not found")]
    PeerNotFound,
    #[error("Peer is out of call range (up to 3 Wi-Fi or Bluetooth hops, every device on 0.7.0 or later)")]
    PeerNotDirect,
    #[error("Voice calls need Wi-Fi or Bluetooth")]
    VoiceNeedsWifi,
    #[error("Messages over LoRa must be 1000 bytes or shorter")]
    TooLongForLora,
    #[error("A call is already in progress")]
    CallInProgress,
    #[error("No active call")]
    NoActiveCall,
    #[error("Invalid input")]
    InvalidInput,
    #[error("Only the group's creator can do that")]
    NotGroupAdmin,
    #[error("Group not found")]
    GroupNotFound,
    #[error("The group is full")]
    GroupFull,
    #[error("The other device needs TerraLink 0.8.0 or later")]
    PeerNeedsUpdate,
    #[error("The other device needs TerraLink 1.1.0 or later")]
    PeerNeedsAlerts,
    #[error("Trust someone first")]
    NoTrustedPeers,
}

#[derive(Clone, Debug)]
pub struct NodeConfig {
    pub display_name: String,
    pub storage_dir: String,
    pub listen_port: u16,
    pub beacon_interval_secs: u32,
    pub enable_discovery: bool,
    pub device_brand: String,
    pub device_model: String,
    pub os_version: String,
    pub app_version: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct LocalIdentity {
    pub peer_id: String,
    pub display_name: String,
    pub listen_port: u16,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct PeerInfo {
    pub peer_id: String,
    pub display_name: String,
    pub ip_address: String,
    pub port: u16,
    pub hop_count: u8,
    /// The peer just before this one on its route (empty = direct neighbour).
    pub route_parent: String,
    pub link_kind: LinkKind,
    /// The route crosses a LoRa link: text only, and replies can take a minute.
    pub slow_route: bool,
    pub last_seen_epoch: u64,
    pub first_seen_epoch: u64,
    pub device_brand: String,
    pub device_model: String,
    pub os_version: String,
    pub app_version: String,
    pub rssi_dbm: i16,
    pub estimated_meters: f32,
    pub battery_percent: u8,
    pub battery_charging: bool,
    pub beacon_interval_secs: u32,
    pub network_mode: String,
    pub direct_neighbors: u16,
    pub reachable_peers: u16,
    pub sound_mode: SoundMode,
    pub volume_percent: u8,
    /// 0–3: how well this peer is reached (0 = no route).
    pub signal_bars: u8,
    /// What the apps show about this peer (labels, route kind, whether it can be called).
    pub status: PeerStatus,
    /// Profile icon and colour: 0 = unknown (draw the default person), otherwise
    /// `1 + icon * 16 + colour` with icon 0–15 and colour 0–9 (see the README).
    pub avatar: u16,
}

/// How this device reaches a peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub enum LinkKind {
    /// Direct, over Wi-Fi, a hotspot, Wi-Fi Direct or a LAN.
    Ip,
    /// Direct, over a Bluetooth link (messages; calls with peers on 0.6.0 or later).
    Bluetooth,
    /// Direct, over a LoRa radio (short messages only, slow).
    Lora,
    /// Through other peers.
    Relayed,
}

/// How a device will alert its user to an incoming message or call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub enum SoundMode {
    Unknown,
    Sound,
    Vibrate,
    Silent,
    DoNotDisturb,
}

impl SoundMode {
    pub(crate) fn to_wire(self) -> u8 {
        match self {
            SoundMode::Unknown => 0,
            SoundMode::Sound => 1,
            SoundMode::Vibrate => 2,
            SoundMode::Silent => 3,
            SoundMode::DoNotDisturb => 4,
        }
    }

    pub(crate) fn from_wire(v: u8) -> Self {
        match v {
            1 => SoundMode::Sound,
            2 => SoundMode::Vibrate,
            3 => SoundMode::Silent,
            4 => SoundMode::DoNotDisturb,
            _ => SoundMode::Unknown,
        }
    }
}

/// One peer on the diagnostics screen: present, or recently lost.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct PeerDiagnostics {
    pub peer_id: String,
    pub display_name: String,
    /// False: recently lost (see `note`).
    pub present: bool,
    /// How it is reached, in words ("Wi-Fi 192.168.0.7:45001", "via Bravo (2 hops)" …).
    pub route: String,
    /// Since anything was heard from it (for a lost peer: since it was lost).
    pub heard_secs_ago: u32,
    pub ip_heard_secs_ago: Option<u32>,
    pub lora_heard_secs_ago: Option<u32>,
    pub signal_bars: u8,
    pub rtt_ms: Option<f32>,
    pub rssi_dbm: i16,
    pub queued_messages: u32,
    /// TCP connections to it that dropped and came back.
    pub link_restarts: u32,
    /// TCP connections to it that failed or timed out.
    pub connect_failures: u32,
    /// TCP connections it refused.
    pub refused: u32,
    pub bluetooth_drops: u32,
    /// Why a lost peer went.
    pub note: String,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct NodeDiagnostics {
    pub network_mode: String,
    pub beacon_interval_secs: u32,
    /// Beacons go out faster for a while after a change.
    pub fast_beacons: bool,
    pub bluetooth_links: u16,
    pub peers: Vec<PeerDiagnostics>,
    /// All of the above as plain text, for copying into a report.
    pub report: String,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct PeerDetails {
    pub peer_id: String,
    pub safety_number: Option<String>,
    pub verified: bool,
    pub rtt_ms: Option<f32>,
    pub first_contact_epoch: Option<u64>,
    pub messages_sent: u32,
    pub messages_received: u32,
    pub calls: u32,
    pub trusted: bool,
    pub blocked: bool,
    pub connection_count: u32,
    pub known_since_epoch: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct NetInterface {
    pub name: String,
    pub ip_address: String,
    pub prefix_len: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub enum DeliveryStatus {
    Pending,
    Sent,
    Delivered,
    Failed,
    /// The recipient opened the conversation (only from 0.5.3, and only if they send receipts).
    Read,
    /// The recipient is away, and another device keeps the message for it in its mailbox
    /// (0.8.0+). It still goes directly if the recipient comes back first.
    Held,
}

/// Unread incoming messages in one conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct UnreadCount {
    /// None = the Emergency Channel, or a group (see `group_id`).
    pub peer_id: Option<String>,
    pub count: u32,
    /// Set for a group's unread messages.
    pub group_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct ChatMessage {
    pub message_id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub recipient_id: Option<String>,
    pub text: String,
    pub timestamp_epoch: u64,
    pub hops: u8,
    pub is_outgoing: bool,
    pub status: DeliveryStatus,
    /// Present for call-history entries (local only, never sent over the mesh).
    pub call: Option<CallRecord>,
    /// Direct message from an untrusted peer received in trusted-only mode (no alert).
    pub is_request: bool,
    /// Set for messages (and call records) in a group chat; `recipient_id` is then None.
    pub group_id: Option<String>,
    /// A voice message (`text` is then empty); play it with `get_voice_clip`.
    pub voice: Option<VoiceInfo>,
    /// Who has an own group message. None for other messages, and for those sent before 1.3.0.
    pub receipts: Option<GroupReceipts>,
}

/// How many of the members a group message was sent to have it, and how many read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct GroupReceipts {
    pub members: u32,
    pub delivered: u32,
    pub read: u32,
}

/// One member in the info view of an own group message (times in epoch seconds).
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct MemberReceipt {
    pub peer_id: String,
    pub display_name: String,
    pub delivered_at: Option<u64>,
    pub read_at: Option<u64>,
    /// It runs a version older than 1.3.0, which doesn't confirm group messages.
    pub needs_update: bool,
}

/// A voice message's length and loudness outline.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct VoiceInfo {
    pub duration_ms: u32,
    /// 40 bars, 0–255, relative to the loudest.
    pub waveform: Vec<u8>,
}

/// What a ping found.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct PingResult {
    /// Round trip in milliseconds; None when no answer came in time.
    pub rtt_ms: Option<f32>,
    pub hops_there: u8,
    pub hops_back: u8,
    /// How the answer came in, e.g. "Bluetooth via MBA-RFHN" or "Wi-Fi, direct".
    pub route: String,
    /// Signal of the link the answer came in on, e.g. "−62 dBm" (direct Bluetooth or LoRa).
    pub signal: Option<String>,
}

/// The info view of one message (times in epoch seconds).
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct MessageInfo {
    pub message_id: String,
    pub is_outgoing: bool,
    /// When the sender sent it (the sender's clock).
    pub sent_at: u64,
    /// Incoming: when it reached this device.
    pub received_at: Option<u64>,
    /// Outgoing direct messages: when the delivery and read receipts came.
    pub delivered_at: Option<u64>,
    pub read_at: Option<u64>,
    pub hops: u8,
    /// Incoming: how it came in, e.g. "Bluetooth via MBA-RFHN", "Wi-Fi, direct".
    pub arrival: Option<String>,
    /// Incoming over a direct Bluetooth or LoRa link: its signal then, e.g. "−62 dBm".
    pub signal: Option<String>,
    /// Outgoing: send attempts so far.
    pub attempts: u32,
    /// Incoming: a device that kept it in its mailbox handed it over.
    pub from_mailbox: bool,
    /// Outgoing: devices keeping it in their mailbox for the recipient.
    pub mailbox_holders: u32,
    /// Own group messages: every member it was sent to, those who read it first.
    pub members: Vec<MemberReceipt>,
}

/// Mail this device keeps for others.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct MailboxUsage {
    pub enabled: bool,
    pub messages: u32,
    pub recipients: u32,
    pub bytes: u64,
}

/// A group chat, as this device knows it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct GroupInfo {
    pub group_id: String,
    pub name: String,
    /// The creator, who adds and removes members.
    pub admin_id: String,
    pub is_admin: bool,
    /// Everyone in the group (this device included), the admin first.
    pub members: Vec<GroupMember>,
    /// This device left or was removed: the history stays, nothing new arrives.
    pub left: bool,
    /// At least one other member can be called now.
    pub can_call: bool,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct GroupMember {
    pub peer_id: String,
    pub display_name: String,
    pub is_me: bool,
    /// Reachable over the mesh now.
    pub is_reachable: bool,
    /// A call to this member would work now.
    pub can_call: bool,
}

/// A peer this device has seen before (persisted across runs).
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct SavedPeerRecord {
    pub peer_id: String,
    pub display_name: String,
    pub last_ip: String,
    pub last_port: u16,
    pub first_seen_epoch: u64,
    pub last_seen_epoch: u64,
    pub connection_count: u32,
    pub is_trusted: bool,
    pub is_blocked: bool,
    pub has_request: bool,
    /// Last known battery percentage; 255 = never known.
    pub battery_percent: u8,
    pub battery_charging: bool,
    /// Last known alert sound mode and volume (255 = unknown).
    pub sound_mode: SoundMode,
    pub volume_percent: u8,
    /// Last known profile icon (see `PeerInfo::avatar`).
    pub avatar: u16,
}

/// How a call ended, from this device's point of view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub enum CallOutcome {
    /// Connected; `duration_secs` is the talk time.
    Completed,
    /// Declined by the callee (outgoing: they declined; incoming: you declined).
    Declined,
    /// Incoming call that was not answered.
    Missed,
    /// Outgoing call you cancelled before it was answered.
    Cancelled,
    /// Outgoing call that rang out unanswered.
    NoAnswer,
    /// Could not be set up or the link dropped while ringing.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct CallRecord {
    pub mode: CallMode,
    pub outcome: CallOutcome,
    pub duration_secs: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub enum CallMode {
    FullDuplex,
    PushToTalk,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub enum CallState {
    RingingIncoming,
    /// This device is calling; the callee hasn't been reached yet.
    RingingOutgoing,
    /// The callee's device is ringing.
    RingingRemote,
    Connected,
    Ended,
    Rejected,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct CallStats {
    pub peer_id: String,
    pub mode: CallMode,
    pub duration_secs: u32,
    pub packet_loss_pct: f32,
    pub bitrate_kbps: f32,
    pub buffer_ms: u32,
    pub packets_sent: u64,
    pub packets_received: u64,
    pub transmitting: bool,
    pub muted: bool,
    /// What carries the voice: "Wi-Fi", "Bluetooth", "Bluetooth Long Range", "Wi-Fi · 2 hops",
    /// or "Reconnecting" while the peer has no path (the call ends after 10 s of that).
    pub transport: String,
    /// Set for a group call.
    pub group_id: Option<String>,
    /// Everyone in the call now (this device included), the host first.
    pub participants: Vec<String>,
}

pub trait NodeEventHandler: Send + Sync {
    fn on_peer_upserted(&self, peer: PeerInfo);
    fn on_peer_lost(&self, peer_id: String);
    fn on_message_received(&self, message: ChatMessage);
    fn on_message_status(&self, message_id: String, status: DeliveryStatus);
    /// More members have an own group message, or read it.
    fn on_group_receipts(&self, message_id: String, receipts: GroupReceipts);
    /// `peer_id` is the other device of a 1:1 call, or the host of a group call (this device's
    /// own id when it hosts); `group_id` is set for a group call.
    fn on_call_state_changed(&self, peer_id: String, state: CallState, mode: CallMode, group_id: Option<String>);
    fn on_remote_ptt(&self, peer_id: String, talking: bool);
    /// Who is in the group call now (this device included), the host first.
    fn on_call_participants(&self, participants: Vec<String>);
    /// A group was created, joined, renamed, or its members changed.
    fn on_group_updated(&self, group: GroupInfo);
    /// This device left a group or was removed from it.
    fn on_group_removed(&self, group_id: String);
    /// A trusted person rings this device or needs help; also when that changed or ended.
    fn on_alert(&self, alert: LoudAlert);
    /// The device this one is ringing answered, or didn't.
    fn on_ring_state(&self, peer_id: String, state: AlertState);
    /// Something about this device's own SOS changed: read it again with `active_sos`.
    fn on_sos_changed(&self);
}

/// Moves bytes over the platform's Bluetooth links. Called on the core's network thread or the
/// thread that called into the core: both methods must only enqueue work and return at once.
pub trait LinkDelegate: Send + Sync {
    /// Queues bytes for the link. Returns false (and the bytes are dropped) when its queue is full.
    fn send_frame(&self, link_id: u32, data: Vec<u8>) -> bool;
    /// Queues one voice frame, written before any frame from `send_frame`. The voice queue is
    /// short (about 3 frames) and drops its oldest frame when full, returning false, so voice
    /// never waits behind a backlog.
    fn send_voice(&self, link_id: u32, data: Vec<u8>) -> bool;
    /// A call starts (or stops) using the link: the platform may ask for a low-latency connection.
    fn link_realtime(&self, link_id: u32, realtime: bool);
    /// Closes the link. The platform need not call `link_closed` for it afterwards.
    fn close_link(&self, link_id: u32);
}

/// Writes to the platform's LoRa radios. Must only enqueue the write and return at once.
pub trait RadioDelegate: Send + Sync {
    /// Queues one ToRadio value. Returns false (and it is dropped) when the queue is full.
    fn write_to_radio(&self, radio_id: u32, data: Vec<u8>) -> bool;
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct RadioStatus {
    pub radio_id: u32,
    pub name: String,
    pub node_num: u32,
    pub ready: bool,
    pub lora_peers: u16,
    pub queued: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct PinnedSite {
    pub address: String,
    pub port: u16,
    pub label: String,
    pub peer_id: String,
    pub peer_name: String,
    pub connected: bool,
}

// ---------------------------------------------------------------------------
// Process-wide node used by the FFI surface
// ---------------------------------------------------------------------------

static NODE: Mutex<Option<Arc<Node>>> = Mutex::new(None);
static LINK_DELEGATE: Mutex<Option<Arc<dyn LinkDelegate>>> = Mutex::new(None);
static RADIO_DELEGATE: Mutex<Option<Arc<dyn RadioDelegate>>> = Mutex::new(None);
/// Radios the platform has attached (id → name), re-attached when the node restarts.
static RADIOS: Mutex<Vec<(u32, String)>> = Mutex::new(Vec::new());
static AUDIO: ArcSwapOption<AudioPipeline> = ArcSwapOption::const_empty();

fn node() -> Result<Arc<Node>, TerraLinkError> {
    NODE.lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or(TerraLinkError::NotRunning)
}

pub fn start_node(config: NodeConfig, handler: Box<dyn NodeEventHandler>) -> Result<(), TerraLinkError> {
    let mut guard = NODE.lock().map_err(|_| TerraLinkError::AlreadyRunning)?;
    if guard.is_some() {
        return Err(TerraLinkError::AlreadyRunning);
    }
    let node = Node::start(config, Arc::from(handler))?;
    if let Some(d) = LINK_DELEGATE.lock().ok().and_then(|d| d.clone()) {
        node.set_link_delegate(d);
    }
    if let Some(d) = RADIO_DELEGATE.lock().ok().and_then(|d| d.clone()) {
        node.set_radio_delegate(d);
    }
    for (id, name) in RADIOS.lock().map(|r| r.clone()).unwrap_or_default() {
        node.radio_attached(id, &name);
    }
    AUDIO.store(Some(node.audio()));
    *guard = Some(Arc::new(node));
    Ok(())
}

pub fn stop_node() {
    let taken = NODE.lock().ok().and_then(|mut g| g.take());
    AUDIO.store(None);
    if let Some(n) = taken {
        n.stop();
    }
}

pub fn local_identity() -> Option<LocalIdentity> {
    node().ok().map(|n| n.identity())
}

pub fn set_beacon_interval(secs: u32) {
    if let Ok(n) = node() {
        n.set_beacon_interval(secs);
    }
}

/// Renames this node while it runs; peers see the new name within a beacon.
pub fn set_display_name(name: String) -> Result<(), TerraLinkError> {
    node()?.set_display_name(&name)
}

pub fn register_external_peer(ip_address: String, port: u16) -> Result<(), TerraLinkError> {
    node()?.register_external_peer(&ip_address, port)
}

/// Registers the platform's Bluetooth link driver (kept across node restarts).
pub fn set_link_delegate(delegate: Box<dyn LinkDelegate>) {
    let d: Arc<dyn LinkDelegate> = Arc::from(delegate);
    if let Ok(mut g) = LINK_DELEGATE.lock() {
        *g = Some(d.clone());
    }
    if let Ok(n) = node() {
        n.set_link_delegate(d);
    }
}

/// A Bluetooth link opened. Link ids must not be reused while the app runs.
pub fn link_opened(link_id: u32, outgoing: bool) {
    match node() {
        Ok(n) => n.link_opened(link_id, outgoing),
        Err(_) => {
            if let Some(d) = LINK_DELEGATE.lock().ok().and_then(|d| d.clone()) {
                d.close_link(link_id);
            }
        }
    }
}

pub fn link_data(link_id: u32, data: Vec<u8>) {
    if let Ok(n) = node() {
        n.link_data(link_id, data);
    }
}

pub fn link_closed(link_id: u32) {
    if let Ok(n) = node() {
        n.link_closed(link_id);
    }
}

/// The platform's Bluetooth link switched to (or from) a slow mode such as Long Range (Coded
/// PHY): calls over it then use a lower bitrate and fewer, larger frames.
pub fn set_link_slow(link_id: u32, slow: bool) {
    if let Ok(n) = node() {
        n.set_link_slow(link_id, slow);
    }
}

/// Whether to open a Bluetooth link to the device advertising `id_prefix` (8+ hex chars).
pub fn link_wanted(id_prefix: String) -> bool {
    node().map(|n| n.link_wanted(&id_prefix)).unwrap_or(false)
}

/// Registers the platform's LoRa radio driver (kept across node restarts).
pub fn set_radio_delegate(delegate: Box<dyn RadioDelegate>) {
    let d: Arc<dyn RadioDelegate> = Arc::from(delegate);
    if let Ok(mut g) = RADIO_DELEGATE.lock() {
        *g = Some(d.clone());
    }
    if let Ok(n) = node() {
        n.set_radio_delegate(d);
    }
}

/// A radio connected. Radio ids must not be reused while it stays attached.
pub fn radio_attached(radio_id: u32, name: String) {
    if let Ok(mut r) = RADIOS.lock() {
        r.retain(|(id, _)| *id != radio_id);
        r.push((radio_id, name.clone()));
    }
    if let Ok(n) = node() {
        n.radio_attached(radio_id, &name);
    }
}

pub fn radio_data(radio_id: u32, data: Vec<u8>) {
    if let Ok(n) = node() {
        n.radio_data(radio_id, data);
    }
}

pub fn radio_detached(radio_id: u32) {
    if let Ok(mut r) = RADIOS.lock() {
        r.retain(|(id, _)| *id != radio_id);
    }
    if let Ok(n) = node() {
        n.radio_detached(radio_id);
    }
}

pub fn radio_status() -> Vec<RadioStatus> {
    node().map(|n| n.radio_status()).unwrap_or_default()
}

pub fn add_pinned_site(address: String, port: u16, label: String) -> Result<(), TerraLinkError> {
    node()?.add_pinned_site(&address, port, &label)
}

pub fn remove_pinned_site(address: String, port: u16) {
    if let Ok(n) = node() {
        n.remove_pinned_site(&address, port);
    }
}

pub fn pinned_sites() -> Vec<PinnedSite> {
    node().map(|n| n.pinned_sites()).unwrap_or_default()
}

pub fn list_peers() -> Vec<PeerInfo> {
    node().map(|n| n.list_peers()).unwrap_or_default()
}

pub fn update_peer_rssi(peer_ref: String, rssi_dbm: i16) {
    if let Ok(n) = node() {
        n.update_peer_rssi(&peer_ref, rssi_dbm);
    }
}

pub fn set_battery_status(percent: u8, charging: bool) {
    if let Ok(n) = node() {
        n.set_battery_status(percent, charging);
    }
}

pub fn get_known_peers() -> Vec<SavedPeerRecord> {
    node().map(|n| n.known_peers()).unwrap_or_default()
}

pub fn set_peer_blocked(peer_id: String, blocked: bool) -> Result<(), TerraLinkError> {
    node()?.set_peer_blocked(&peer_id, blocked)
}

pub fn set_peer_trusted(peer_id: String, trusted: bool) -> Result<(), TerraLinkError> {
    node()?.set_peer_trusted(&peer_id, trusted)
}

pub fn set_trusted_only_mode(enabled: bool) {
    if let Ok(n) = node() {
        n.set_trusted_only_mode(enabled);
    }
}

pub fn get_trusted_only_mode() -> bool {
    node().map(|n| n.trusted_only_mode()).unwrap_or(false)
}

pub fn set_sound_status(mode: SoundMode, volume_percent: u8) {
    if let Ok(n) = node() {
        n.set_sound_status(mode, volume_percent);
    }
}

pub fn set_network_mode(mode: String) {
    if let Ok(n) = node() {
        n.set_network_mode(&mode);
    }
}

pub fn get_peer_details(peer_id: String) -> Option<PeerDetails> {
    node().ok().and_then(|n| n.peer_details(&peer_id))
}

pub fn get_diagnostics() -> Option<NodeDiagnostics> {
    node().ok().map(|n| n.diagnostics())
}

pub fn set_peer_verified(peer_id: String, verified: bool) -> Result<(), TerraLinkError> {
    node()?.set_peer_verified(&peer_id, verified)
}

pub fn network_interfaces() -> Vec<NetInterface> {
    discovery::network_interfaces()
}

pub fn send_direct_message(peer_id: String, text: String) -> Result<String, TerraLinkError> {
    node()?.send_direct_message(&peer_id, &text)
}

/// Puts a failed direct message back in the queue with a fresh set of attempts.
pub fn retry_message(message_id: String) -> Result<(), TerraLinkError> {
    node()?.retry_message(&message_id)
}

pub fn get_message_history_before(peer_id: Option<String>, before_message_id: String, limit: u32) -> Vec<ChatMessage> {
    node().map(|n| n.history_before(peer_id.as_deref(), &before_message_id, limit)).unwrap_or_default()
}

pub fn get_message_history_from(peer_id: Option<String>, message_id: String, limit: u32) -> Vec<ChatMessage> {
    node().map(|n| n.history_from(peer_id.as_deref(), &message_id, limit)).unwrap_or_default()
}

pub fn search_messages(peer_id: Option<String>, query: String, limit: u32) -> Vec<ChatMessage> {
    node().map(|n| n.search(peer_id.as_deref(), &query, limit)).unwrap_or_default()
}

pub fn get_unread_counts() -> Vec<UnreadCount> {
    node().map(|n| n.unread_counts()).unwrap_or_default()
}

pub fn mark_read(peer_id: Option<String>) {
    if let Ok(n) = node() {
        n.mark_read(peer_id.as_deref());
    }
}

pub fn set_read_receipts(enabled: bool) {
    if let Ok(n) = node() {
        n.set_read_receipts(enabled);
    }
}

// ---- Shared labels, for values the apps hold outside a PeerInfo (known devices) ----

pub fn sound_label(mode: SoundMode, volume: u8) -> String {
    labels::sound_label(mode, volume)
}

pub fn sound_is_quiet(mode: SoundMode, volume: u8) -> bool {
    labels::sound_is_quiet(mode, volume)
}

pub fn battery_label(percent: u8, charging: bool) -> String {
    labels::battery_label(percent, charging)
}

pub fn battery_level(percent: u8, charging: bool) -> BatteryLevel {
    labels::battery_level(percent, charging)
}

/// "Just now", "5 min ago", …; None from a day on (show the date instead).
pub fn relative_time(epoch: u64, now_epoch: u64) -> Option<String> {
    labels::relative_time(epoch, now_epoch)
}

pub fn get_read_receipts() -> bool {
    node().map(|n| n.read_receipts()).unwrap_or(true)
}

pub fn send_broadcast_message(text: String) -> Result<String, TerraLinkError> {
    node()?.send_broadcast_message(&text)
}

pub fn get_message_history(peer_id: Option<String>, limit: u32) -> Vec<ChatMessage> {
    node()
        .map(|n| n.history(peer_id.as_deref(), limit))
        .unwrap_or_default()
}

pub fn start_call(peer_id: String, mode: CallMode) -> Result<(), TerraLinkError> {
    node()?.start_call(&peer_id, mode)
}

pub fn accept_call() -> Result<(), TerraLinkError> {
    node()?.accept_call()
}

pub fn reject_call() {
    if let Ok(n) = node() {
        n.reject_call();
    }
}

pub fn end_call() {
    if let Ok(n) = node() {
        n.end_call();
    }
}

pub fn set_ptt_transmitting(active: bool) {
    if let Ok(n) = node() {
        n.set_ptt_transmitting(active);
    }
}

pub fn set_mic_muted(muted: bool) {
    if let Ok(n) = node() {
        n.set_mic_muted(muted);
    }
}

pub fn get_call_stats() -> Option<CallStats> {
    node().ok().and_then(|n| n.call_stats())
}

// ---- Groups ----

pub fn create_group(name: String, member_ids: Vec<String>) -> Result<GroupInfo, TerraLinkError> {
    node()?.create_group(&name, &member_ids)
}

pub fn list_groups() -> Vec<GroupInfo> {
    node().map(|n| n.list_groups()).unwrap_or_default()
}

pub fn get_group(group_id: String) -> Option<GroupInfo> {
    node().ok().and_then(|n| n.group_info(&group_id))
}

pub fn add_group_members(group_id: String, member_ids: Vec<String>) -> Result<GroupInfo, TerraLinkError> {
    node()?.add_group_members(&group_id, &member_ids)
}

pub fn remove_group_member(group_id: String, peer_id: String) -> Result<GroupInfo, TerraLinkError> {
    node()?.remove_group_member(&group_id, &peer_id)
}

pub fn rename_group(group_id: String, name: String) -> Result<GroupInfo, TerraLinkError> {
    node()?.rename_group(&group_id, &name)
}

pub fn leave_group(group_id: String) -> Result<(), TerraLinkError> {
    node()?.leave_group(&group_id)
}

/// Leaves the group if still in it, then forgets it and its messages on this device.
pub fn delete_group(group_id: String) -> Result<(), TerraLinkError> {
    node()?.delete_group(&group_id)
}

/// Sends a group message (flooded; members on 1.3.0 or later confirm it). Returns its message id.
pub fn send_group_message(group_id: String, text: String) -> Result<String, TerraLinkError> {
    node()?.send_group_message(&group_id, &text)
}

pub fn get_group_history(group_id: String, limit: u32) -> Vec<ChatMessage> {
    node().map(|n| n.group_history(&group_id, None, limit)).unwrap_or_default()
}

pub fn get_group_history_before(group_id: String, before_message_id: String, limit: u32) -> Vec<ChatMessage> {
    node().map(|n| n.group_history(&group_id, Some(&before_message_id), limit)).unwrap_or_default()
}

pub fn mark_group_read(group_id: String) {
    if let Ok(n) = node() {
        n.mark_group_read(&group_id);
    }
}

/// Calls every member of the group that can be reached for a call (up to 5); this device hosts.
pub fn start_group_call(group_id: String, mode: CallMode) -> Result<(), TerraLinkError> {
    node()?.start_group_call(&group_id, mode)
}

// ---- 0.8.0: voice messages, deleting, ping, message info, mailbox, profile icon ----------

pub fn send_voice_message(peer_id: String, pcm: Vec<i16>) -> Result<ChatMessage, TerraLinkError> {
    node()?.send_voice_message(&peer_id, &pcm)
}

pub fn send_group_voice_message(group_id: String, pcm: Vec<i16>) -> Result<ChatMessage, TerraLinkError> {
    node()?.send_group_voice_message(&group_id, &pcm)
}

pub fn get_voice_clip(message_id: String) -> Result<Vec<i16>, TerraLinkError> {
    node()?.voice_clip(&message_id)
}

pub fn delete_message(message_id: String) -> bool {
    node().map(|n| n.delete_message(&message_id)).unwrap_or(false)
}

pub fn delete_conversation(peer_id: String) {
    if let Ok(n) = node() {
        n.delete_conversation(&peer_id);
    }
}

pub fn delete_group_history(group_id: String) {
    if let Ok(n) = node() {
        n.delete_group_history(&group_id);
    }
}

pub fn delete_emergency_history() {
    if let Ok(n) = node() {
        n.delete_emergency_history();
    }
}

pub fn ping_peer(peer_id: String) -> Result<PingResult, TerraLinkError> {
    node()?.ping_peer(&peer_id)
}

/// Makes a trusted person's device sound at full volume, so that it can be found.
pub fn ring_peer(peer_id: String) -> Result<(), TerraLinkError> {
    node()?.ring_peer(&peer_id)
}

pub fn stop_ring(peer_id: String) {
    if let Ok(n) = node() {
        n.stop_ring(&peer_id);
    }
}

pub fn ring_state(peer_id: String) -> Option<AlertState> {
    node().ok()?.ring_state(&peer_id)
}

/// Alerts every trusted person, and sends each the message (with the location, when known).
pub fn send_sos(location: Option<SharedLocation>) -> Result<(), TerraLinkError> {
    node()?.send_sos(location)
}

/// A location found after the SOS went out: follows in a second message.
pub fn set_sos_location(location: SharedLocation) {
    if let Ok(n) = node() {
        n.set_sos_location(location);
    }
}

/// "I'm safe": stops the sirens and says so.
pub fn end_sos() {
    if let Ok(n) = node() {
        n.end_sos();
    }
}

pub fn active_sos() -> Option<ActiveSos> {
    node().ok()?.active_sos()
}

/// Alerts from others that are still going on, newest first.
pub fn active_alerts() -> Vec<LoudAlert> {
    node().map(|n| n.active_alerts()).unwrap_or_default()
}

/// What this device did with an alert, or what the person here answered.
pub fn answer_alert(peer_id: String, id: u32, state: AlertState) {
    if let Ok(n) = node() {
        n.answer_alert(&peer_id, id, state);
    }
}

pub fn set_loud_alerts(enabled: bool) {
    if let Ok(n) = node() {
        n.set_loud_alerts(enabled);
    }
}

pub fn get_loud_alerts() -> bool {
    node().map(|n| n.loud_alerts()).unwrap_or(true)
}

pub fn get_message_info(message_id: String) -> Option<MessageInfo> {
    node().ok()?.message_info(&message_id)
}

pub fn set_mailbox_enabled(enabled: bool) {
    if let Ok(n) = node() {
        n.set_mailbox_enabled(enabled);
    }
}

pub fn get_mailbox_usage() -> Option<MailboxUsage> {
    node().ok().map(|n| n.mailbox_usage())
}

pub fn set_avatar(avatar: u16) {
    if let Ok(n) = node() {
        n.set_avatar(avatar);
    }
}

pub fn get_avatar() -> u16 {
    node().map(|n| n.avatar()).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Real-time audio C ABI (see include/terralink_audio.h)
// ---------------------------------------------------------------------------

/// # Safety
/// `samples` must point to `frames` readable `i16` values.
#[no_mangle]
pub unsafe extern "C" fn terralink_audio_write_capture(samples: *const i16, frames: usize) {
    if samples.is_null() || frames == 0 {
        return;
    }
    let guard = AUDIO.load();
    if let Some(a) = guard.as_ref() {
        a.write_capture(std::slice::from_raw_parts(samples, frames));
    }
}

/// # Safety
/// `out` must point to `frames` writable `i16` values.
#[no_mangle]
pub unsafe extern "C" fn terralink_audio_read_playback(out: *mut i16, frames: usize) {
    if out.is_null() || frames == 0 {
        return;
    }
    let out = std::slice::from_raw_parts_mut(out, frames);
    let guard = AUDIO.load();
    match guard.as_ref() {
        Some(a) => a.read_playback(out),
        None => out.fill(0),
    }
}
