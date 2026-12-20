//! Multi-hop mesh: wire format, distance-vector routing table and duplicate cache.

use crate::{
    alerts::{AlertKind, AlertState},
    discovery::now_epoch,
    telemetry::{distance_bucket, rssi_to_meters, smooth_rssi, smooth_rtt, RSSI_UNKNOWN},
    transport::LinkTarget,
    LinkKind, PeerInfo, SoundMode,
};
use lru::LruCache;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    num::NonZeroUsize,
    time::{Duration, Instant},
};

pub const DEFAULT_TTL: u8 = 5;
pub const MAX_HOPS: u8 = 5;
pub const MAX_ANNOUNCED: usize = 64;
pub const MAX_NAME_CHARS: usize = 48;
const SEEN_CAPACITY: usize = 1024;
const MAX_META_CHARS: usize = 48;
/// BLE readings older than this are treated as unknown.
pub const RSSI_STALE: Duration = Duration::from_secs(30);
/// Minimum spacing between RSSI-driven UI updates for one peer.
const RSSI_EMIT_INTERVAL: Duration = Duration::from_secs(2);
/// First app version that accepts `AnnouncedPeer::parent`. Older builds reject the longer
/// array, so they are sent the old layout.
const ROUTE_PARENT_SINCE: (u32, u32, u32) = (0, 4, 5);
/// First app version that accepts `AnnouncedPeer::slow` (and LoRa links).
const SLOW_SINCE: (u32, u32, u32) = (0, 5, 0);
/// LoRa neighbours, and peers reached through one, hear from us only every few minutes.
pub const SLOW_PRUNE: Duration = Duration::from_secs(15 * 60);
/// Most peers in one LoRa segment announce (airtime is scarce).
pub const SEGMENT_ANNOUNCED: usize = 24;
/// Names in LoRa segment announces are cut to this many characters.
const SEGMENT_NAME_CHARS: usize = 16;

/// How a neighbour's hello reached us.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectLink {
    /// Over IP; the address is the neighbour's listen address.
    Ip(SocketAddr),
    /// Over a platform Bluetooth link.
    Ble(u32),
    /// Heard on a LoRa radio's mesh: the radio and the sender's Meshtastic node number.
    Lora { radio: u32, node: u32 },
}

/// Result of recording a direct neighbour.
#[derive(Debug, Default)]
pub struct DirectUpdate {
    /// Updated info when something the UI shows changed.
    pub info: Option<PeerInfo>,
    /// The peer was not a direct neighbour before.
    pub is_new: bool,
    /// A Bluetooth link to close: IP reaches the peer, so Bluetooth is no longer needed.
    pub close_ble: Option<u32>,
    /// Peers that went away: a LoRa node number now belongs to someone else.
    pub lost: Vec<String>,
}

/// One frame on a link.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum Wire {
    /// First frame on every outbound connection: identifies the sender & its listen port.
    Hello(Hello),
    Env(Envelope),
    /// The sender is shutting down: drop it now instead of waiting for it to go quiet. Sent
    /// only to builds from 0.5.2, as older ones close a link on a frame they can't read.
    Bye { peer_id: String },
    /// Voice packets of the active call over a Bluetooth link (UDP carries them over IP): each is
    /// the 12-byte header, the sealed Opus frame and its tag. One per frame normally, two on a
    /// slow link. Sent only to builds from 0.6.0 (`understands_ble_voice`).
    Voice(Vec<serde_bytes::ByteBuf>),
    /// Voice packets on their way to a peer further away (see `RelayedVoice`): relays pass them
    /// on without opening them. Sent only to builds from 0.7.0 (`understands_groups`).
    VoiceRelay(Vec<serde_bytes::ByteBuf>),
}

/// Whether a call to a peer reached through relays can work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RelayCall {
    /// Up to `MAX_VOICE_HOPS` away over Wi-Fi and Bluetooth, every device on 0.7.0+.
    Ok,
    /// More than `MAX_VOICE_HOPS` hops away.
    TooFar,
    /// The peer, or a relay on the way, runs a build before 0.7.0.
    NeedsUpdate,
    /// Not relayed, or the route crosses LoRa.
    #[default]
    No,
}

/// A relayed voice packet: `[RELAY_MAGIC][ttl][dst 16 bytes][src 16 bytes]` and then the
/// ordinary voice packet, still sealed end to end. Over IP it travels as one UDP datagram.
pub const RELAY_MAGIC: u8 = 0xF7;
pub const RELAY_HEADER: usize = 2 + 16 + 16;
/// Calls reach peers at most this many hops away.
pub const MAX_VOICE_HOPS: u8 = 3;

/// The parts of a relayed voice packet.
pub struct RelayedVoice<'a> {
    pub ttl: u8,
    pub dst: String,
    pub src: String,
    pub packet: &'a [u8],
}

impl<'a> RelayedVoice<'a> {
    pub fn parse(buf: &'a [u8]) -> Option<Self> {
        if buf.len() <= RELAY_HEADER || buf[0] != RELAY_MAGIC {
            return None;
        }
        Some(Self {
            ttl: buf[1],
            dst: hex16(&buf[2..18]),
            src: hex16(&buf[18..34]),
            packet: &buf[RELAY_HEADER..],
        })
    }

    /// The relay header for a packet from `src` to `dst` (both valid PeerIDs).
    pub fn header(ttl: u8, dst: &str, src: &str) -> Option<[u8; RELAY_HEADER]> {
        let mut h = [0u8; RELAY_HEADER];
        h[0] = RELAY_MAGIC;
        h[1] = ttl;
        h[2..18].copy_from_slice(&unhex16(dst)?);
        h[18..34].copy_from_slice(&unhex16(src)?);
        Some(h)
    }
}

fn hex16(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The 16 bytes of a PeerID or group id (32 lowercase hex digits).
pub fn unhex16(s: &str) -> Option<[u8; 16]> {
    if !valid_peer_id(s) {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Hello {
    pub peer_id: String,
    pub name: String,
    pub port: u16,
    #[serde(default)]
    pub meta: DeviceMeta,
    #[serde(default)]
    pub status: PeerStatus,
}

/// Static device description advertised in beacons, hellos and announces (plaintext).
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(default)]
pub struct DeviceMeta {
    pub brand: String,
    pub model: String,
    pub os: String,
    pub app: String,
}

impl DeviceMeta {
    /// Bounds and strips control characters from untrusted wire values.
    pub fn sanitized(&self) -> Self {
        Self {
            brand: clean_meta(&self.brand),
            model: clean_meta(&self.model),
            os: clean_meta(&self.os),
            app: clean_meta(&self.app),
        }
    }
}

/// Dynamic status advertised with every beacon and announce.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(default)]
pub struct PeerStatus {
    /// Battery percentage; 255 = unknown / no battery.
    pub battery: u8,
    pub charging: bool,
    /// Discovery beacon interval in seconds (0 = unknown).
    pub beacon_secs: u32,
    /// Connectivity label, e.g. "Wi-Fi Direct · host", "Local LAN".
    pub net: String,
    /// Self-reported number of direct neighbours.
    pub direct: u16,
    /// Self-reported number of reachable peers.
    pub reach: u16,
    /// Alert sound mode: 0 unknown, 1 sound, 2 vibrate, 3 silent, 4 do not disturb.
    pub sound: u8,
    /// Ringer / output volume percentage; 255 = unknown.
    pub volume: u8,
    /// Profile icon and colour (0.8.0+): `1 + icon * 16 + colour`; 0 = not said. Left off the
    /// wire when 0, and never sent to older builds, which would reject the extra field.
    pub avatar: u16,
}

/// Profile icons and colours each platform draws the same way.
pub const AVATAR_ICONS: u16 = 16;
pub const AVATAR_COLOURS: u16 = 10;

/// A valid avatar value, or 0.
pub fn clean_avatar(v: u16) -> u16 {
    if v >= 1 && v - 1 < AVATAR_ICONS * 16 && (v - 1) % 16 < AVATAR_COLOURS {
        v
    } else {
        0
    }
}

impl Serialize for PeerStatus {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let with_avatar = self.avatar != 0;
        let mut st = s.serialize_struct("PeerStatus", 8 + usize::from(with_avatar))?;
        st.serialize_field("battery", &self.battery)?;
        st.serialize_field("charging", &self.charging)?;
        st.serialize_field("beacon_secs", &self.beacon_secs)?;
        st.serialize_field("net", &self.net)?;
        st.serialize_field("direct", &self.direct)?;
        st.serialize_field("reach", &self.reach)?;
        st.serialize_field("sound", &self.sound)?;
        st.serialize_field("volume", &self.volume)?;
        if with_avatar {
            st.serialize_field("avatar", &self.avatar)?;
        } else {
            st.skip_field("avatar")?;
        }
        st.end()
    }
}

impl Default for PeerStatus {
    fn default() -> Self {
        Self {
            battery: 255,
            charging: false,
            beacon_secs: 0,
            net: String::new(),
            direct: 0,
            reach: 0,
            sound: 0,
            volume: 255,
            avatar: 0,
        }
    }
}

impl PeerStatus {
    /// This status, keeping `old`'s avatar when this one doesn't say (beacons and older
    /// builds never carry it).
    pub fn keep_avatar(mut self, old: &PeerStatus) -> Self {
        if self.avatar == 0 {
            self.avatar = old.avatar;
        }
        self
    }

    /// Without the avatar, for a device older than 0.8.0.
    pub fn without_avatar(mut self) -> Self {
        self.avatar = 0;
        self
    }

    pub fn sanitized(&self) -> Self {
        Self {
            battery: if self.battery <= 100 { self.battery } else { 255 },
            charging: self.charging && self.battery <= 100,
            beacon_secs: self.beacon_secs.min(3600),
            net: clean_meta(&self.net),
            direct: self.direct,
            reach: self.reach,
            sound: if self.sound <= 4 { self.sound } else { 0 },
            volume: if self.volume <= 100 { self.volume } else { 255 },
            avatar: clean_avatar(self.avatar),
        }
    }
}

pub fn clean_meta(s: &str) -> String {
    let v: String = s.chars().filter(|c| !c.is_control()).take(MAX_META_CHARS).collect();
    v.trim().to_string()
}

/// Store-and-forward unit. `id` is the 128-bit MessageUUID used for duplicate suppression.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Envelope {
    #[serde(with = "serde_bytes")]
    pub id: Vec<u8>,
    pub src: String,
    /// `None` = flood to every reachable node (Emergency Broadcast).
    pub dst: Option<String>,
    pub ttl: u8,
    pub hops: u8,
    pub body: Body,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum Body {
    Handshake {
        stage: u8,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    /// Noise-encrypted `SecurePayload`.
    Secure {
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    /// "I could not decrypt your message: please re-handshake."
    SessionReset,
    Broadcast(BroadcastMsg),
    Announce {
        peers: Vec<AnnouncedPeer>,
        /// The sender's own status (keeps it fresh when multicast beacons are blocked).
        #[serde(default)]
        status: Option<PeerStatus>,
    },
    /// A group message, sealed with the group's key and flooded like a broadcast (0.7.0+;
    /// never sent to older neighbours, which would close the link).
    Group(GroupEnvelope),
    /// `Announce` for 1.2.0+ neighbours: only what changed since the one before it. `reset`:
    /// forget the earlier ones, `changed` is the whole list. Never sent to older neighbours.
    Routes {
        seq: u32,
        reset: bool,
        changed: Vec<AnnouncedPeer>,
        gone: Vec<String>,
        status: Option<PeerStatus>,
    },
    /// "I missed some of your `Routes`: send the whole list."
    RoutesAsk,
    /// Broadcasts and group messages for someone who was out of reach (1.2.0+ neighbours only).
    Carry(crate::carry::CarryOp),
}

impl Body {
    /// Between two neighbours only: never relayed.
    pub fn stays_on_link(&self) -> bool {
        matches!(self, Body::Announce { .. } | Body::Routes { .. } | Body::RoutesAsk | Body::Carry(_))
    }
}

/// `Body::Group`: only members holding the key for `epoch` can open `sealed`.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct GroupEnvelope {
    pub group_id: String,
    pub epoch: u32,
    #[serde(with = "serde_bytes")]
    pub nonce: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub sealed: Vec<u8>,
}

/// What a `GroupEnvelope` carries: a message signed by its sender's identity key.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct GroupMsg {
    pub message_id: String,
    pub sender_name: String,
    pub text: String,
    pub ts: u64,
    #[serde(with = "serde_bytes")]
    pub ed_pub: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub sig: Vec<u8>,
    /// One part of a voice message (0.8.0+); `text` is then the part's digest, which the
    /// signature covers. Left off the wire otherwise, so 0.7.x members still read text
    /// messages (and drop voice parts, which they can't decode).
    #[serde(default)]
    pub clip: Option<ClipPart>,
}

impl Serialize for GroupMsg {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut st = s.serialize_struct("GroupMsg", 6 + usize::from(self.clip.is_some()))?;
        st.serialize_field("message_id", &self.message_id)?;
        st.serialize_field("sender_name", &self.sender_name)?;
        st.serialize_field("text", &self.text)?;
        st.serialize_field("ts", &self.ts)?;
        st.serialize_field("ed_pub", serde_bytes::Bytes::new(&self.ed_pub))?;
        st.serialize_field("sig", serde_bytes::Bytes::new(&self.sig))?;
        match &self.clip {
            Some(c) => st.serialize_field("clip", c)?,
            None => st.skip_field("clip")?,
        }
        st.end()
    }
}

/// One part of a voice message. The first part also names the clip's length and waveform.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ClipPart {
    pub message_id: String,
    pub part: u8,
    pub parts: u8,
    pub ts: u64,
    pub sender_name: String,
    pub duration_ms: u32,
    #[serde(with = "serde_bytes")]
    pub waveform: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub data: Vec<u8>,
}

/// Mailbox traffic between a sender, a device holding mail, and the recipient (0.8.0+).
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum MailOp {
    /// Keep `sealed` for `to` until `expires` (epoch seconds).
    Deposit {
        mail_id: String,
        to: String,
        expires: u64,
        #[serde(with = "serde_bytes")]
        sealed: Vec<u8>,
    },
    /// The holder keeps these.
    Held { mail_ids: Vec<String> },
    /// The holder won't keep these (its mailbox is off or full).
    Refused { mail_ids: Vec<String> },
    /// Mail kept for the recipient.
    Deliver { items: Vec<MailItem> },
    /// The recipient has these: the holder can forget them.
    Taken { mail_ids: Vec<String> },
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MailItem {
    pub mail_id: String,
    #[serde(with = "serde_bytes")]
    pub sealed: Vec<u8>,
}

/// What sealed mail holds: a `SecurePayload` from `from`, signed for its recipient.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MailInner {
    pub from: String,
    #[serde(with = "serde_bytes")]
    pub ed_pub: Vec<u8>,
    pub ts: u64,
    #[serde(with = "serde_bytes")]
    pub payload: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub sig: Vec<u8>,
}

/// A group member as the admin lists it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct GroupMemberWire {
    pub id: String,
    pub name: String,
}

/// Group membership and keys, sent pairwise inside Noise sessions (`SecurePayload::Group`).
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum GroupControl {
    /// From the admin: the group as it is now, with the key for `epoch`.
    Update {
        group_id: String,
        name: String,
        admin: String,
        epoch: u32,
        /// Goes up with every change; members confirm it with `Ack`.
        version: u32,
        #[serde(with = "serde_bytes")]
        key: Vec<u8>,
        members: Vec<GroupMemberWire>,
    },
    /// A member has the group as of `version`.
    Ack { group_id: String, version: u32 },
    /// A member leaves (sent to the admin).
    Leave { group_id: String },
    /// The admin removed this member, or deleted the group.
    Removed { group_id: String },
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct BroadcastMsg {
    pub message_id: String,
    pub sender_name: String,
    pub text: String,
    pub ts: u64,
    #[serde(with = "serde_bytes")]
    pub ed_pub: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub sig: Vec<u8>,
}

#[derive(Deserialize, Debug, Clone, Default, PartialEq, Eq)]
pub struct AnnouncedPeer {
    pub id: String,
    pub name: String,
    pub hops: u8,
    #[serde(default)]
    pub meta: DeviceMeta,
    #[serde(default)]
    pub status: PeerStatus,
    /// The node just before `id` on the sender's route; empty when `id` is the sender's own
    /// neighbour or the route is unknown. Must stay the last field: it is left off the wire
    /// when empty (unless `slow` follows), and never sent to builds older than `ROUTE_PARENT_SINCE`.
    #[serde(default)]
    pub parent: String,
    /// The sender's route to `id` crosses a LoRa link. Left off the wire when false; never sent
    /// to builds older than `SLOW_SINCE`.
    #[serde(default)]
    pub slow: bool,
}

/// Structs travel as MessagePack arrays, so optional fields can only be left off the end:
/// `parent` goes out when it is set or `slow` follows it.
impl Serialize for AnnouncedPeer {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let with_parent = !self.parent.is_empty() || self.slow;
        let n = 5 + usize::from(with_parent) + usize::from(self.slow);
        let mut st = s.serialize_struct("AnnouncedPeer", n)?;
        st.serialize_field("id", &self.id)?;
        st.serialize_field("name", &self.name)?;
        st.serialize_field("hops", &self.hops)?;
        st.serialize_field("meta", &self.meta)?;
        st.serialize_field("status", &self.status)?;
        if with_parent {
            st.serialize_field("parent", &self.parent)?;
        } else {
            st.skip_field("parent")?;
        }
        if self.slow {
            st.serialize_field("slow", &self.slow)?;
        } else {
            st.skip_field("slow")?;
        }
        st.end()
    }
}

/// True when app version `app` ("0.4.5", "1.2") is `since` or newer. Empty or unparsable
/// versions count as old.
fn app_at_least(app: &str, since: (u32, u32, u32)) -> bool {
    let mut parts = app.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty());
    let mut next = || parts.next().and_then(|n| n.parse::<u32>().ok());
    match next() {
        Some(major) => (major, next().unwrap_or(0), next().unwrap_or(0)) >= since,
        None => false,
    }
}

/// True when a peer running app version `app` understands `AnnouncedPeer::parent`.
pub fn supports_route_parent(app: &str) -> bool {
    app_at_least(app, ROUTE_PARENT_SINCE)
}

/// True when a peer running app version `app` understands `AnnouncedPeer::slow`.
pub fn supports_slow(app: &str) -> bool {
    app_at_least(app, SLOW_SINCE)
}

/// From 0.5.2 a callee says when it starts ringing, and a node says goodbye when it stops.
const V0_5_2: (u32, u32, u32) = (0, 5, 2);

pub fn sends_ringing(app: &str) -> bool {
    app_at_least(app, V0_5_2)
}

pub fn understands_bye(app: &str) -> bool {
    app_at_least(app, V0_5_2)
}

/// From 0.5.3 several queued messages travel in one `SecurePayload::Batch`, answered by `Acks`.
const V0_5_3: (u32, u32, u32) = (0, 5, 3);

pub fn understands_batch(app: &str) -> bool {
    app_at_least(app, V0_5_3)
}

/// From 0.5.3 a recipient can say it read messages (`SecurePayload::Read`).
pub fn understands_read(app: &str) -> bool {
    app_at_least(app, V0_5_3)
}

/// From 0.6.0 calls run over Bluetooth links, with voice in `Wire::Voice` frames.
const V0_6_0: (u32, u32, u32) = (0, 6, 0);

pub fn understands_ble_voice(app: &str) -> bool {
    app_at_least(app, V0_6_0)
}

/// From 0.7.0: group chats (`Body::Group`, `SecurePayload::Group`), group calls, and calls
/// relayed over several hops (`Wire::VoiceRelay`).
const V0_7_0: (u32, u32, u32) = (0, 7, 0);

pub fn understands_groups(app: &str) -> bool {
    app_at_least(app, V0_7_0)
}

/// From 0.8.0: voice messages (`SecurePayload::ClipPart`, `GroupMsg::clip`), the mailbox
/// (`SecurePayload::Mail`), ping (`Ping`/`Pong`) and profile icons (`PeerStatus::avatar`).
const V0_8_0: (u32, u32, u32) = (0, 8, 0);

pub fn understands_v8(app: &str) -> bool {
    app_at_least(app, V0_8_0)
}

/// From 1.1.0: loud alerts (`SecurePayload::Alert`).
const V1_1_0: (u32, u32, u32) = (1, 1, 0);

pub fn understands_v11(app: &str) -> bool {
    app_at_least(app, V1_1_0)
}

/// From 1.2.0: routing updates with only the changes (`Body::Routes`, `Body::RoutesAsk`), and
/// carried broadcasts and group messages (`Body::Carry`).
const V1_2_0: (u32, u32, u32) = (1, 2, 0);

pub fn understands_v12(app: &str) -> bool {
    app_at_least(app, V1_2_0)
}

/// From 1.3.0: delivery and read receipts for group messages (`Acks` and `Read` with their ids).
const V1_3_0: (u32, u32, u32) = (1, 3, 0);

pub fn understands_v13(app: &str) -> bool {
    app_at_least(app, V1_3_0)
}

/// One message inside `SecurePayload::Batch`; the same fields as `SecurePayload::Chat`.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct BatchedChat {
    pub message_id: String,
    pub sender_name: String,
    pub text: String,
    pub ts: u64,
}

/// Plaintext carried inside `Body::Secure`.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum SecurePayload {
    Chat {
        message_id: String,
        sender_name: String,
        text: String,
        ts: u64,
    },
    Ack {
        message_id: String,
    },
    Signal(CallSignal),
    /// Queued messages sent together (0.5.3+; older builds drop unknown payloads).
    Batch {
        chats: Vec<BatchedChat>,
    },
    /// Receipts for a `Batch`.
    Acks {
        message_ids: Vec<String>,
    },
    /// The recipient opened the conversation with these messages (0.5.3+).
    Read {
        message_ids: Vec<String>,
    },
    /// Group membership and keys (0.7.0+).
    Group(GroupControl),
    /// One part of a voice message (0.8.0+; older builds drop unknown payloads).
    ClipPart(ClipPart),
    /// Mailbox traffic (0.8.0+).
    Mail(MailOp),
    /// Round-trip test (0.8.0+): answered with `Pong` carrying the hops the ping took.
    Ping { nonce: u64 },
    Pong { nonce: u64, hops: u8 },
    /// Ring and SOS (1.1.0+; older builds drop unknown payloads).
    Alert(AlertOp),
}

/// A loud alert, its answers and its end. `id` is the sender's own.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum AlertOp {
    Start {
        id: u32,
        kind: AlertKind,
        /// When it began, by the sender's clock.
        epoch: u64,
        /// Latitude, longitude, accuracy in metres.
        location: Option<(f64, f64, Option<u32>)>,
    },
    State { id: u32, state: AlertState },
    Stop { id: u32 },
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum CallSignal {
    Invite {
        session_id: u32,
        #[serde(with = "serde_bytes")]
        salt: Vec<u8>,
        ptt: bool,
    },
    Accept { session_id: u32 },
    Reject { session_id: u32 },
    End { session_id: u32 },
    PttStart { session_id: u32 },
    PttStop { session_id: u32 },
    /// The callee is ringing (sent from 0.5.2). Older builds can't decode it and drop it.
    Ringing { session_id: u32 },
    /// An invitation to the host's call with `group_id` (0.7.0+): like `Invite` otherwise.
    GroupInvite {
        session_id: u32,
        #[serde(with = "serde_bytes")]
        salt: Vec<u8>,
        ptt: bool,
        group_id: String,
    },
    /// From the host of a group call: who is in it now, host first.
    Roster { session_id: u32, members: Vec<String> },
    /// From the host of a group call: `peer_id` started or stopped talking (walkie-talkie).
    Talking { session_id: u32, peer_id: String, talking: bool },
}

pub fn valid_peer_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn clean_name(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect();
    let s = s.trim();
    if s.is_empty() {
        "Unnamed".to_string()
    } else {
        s.to_string()
    }
}

// ---------------------------------------------------------------------------
// Duplicate suppression
// ---------------------------------------------------------------------------

/// Each id with the most hops left that a copy of it came with.
pub struct SeenCache(LruCache<[u8; 16], u8>);

/// What another copy of a flood is worth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visit {
    New,
    /// Known already, but this copy can travel further than the ones before it.
    Further,
    Repeat,
}

impl Default for SeenCache {
    fn default() -> Self {
        Self(LruCache::new(NonZeroUsize::new(SEEN_CAPACITY).expect("non-zero")))
    }
}

impl SeenCache {
    /// Returns true when `id` had not been seen before. Every later copy is a repeat.
    pub fn insert(&mut self, id: [u8; 16]) -> bool {
        self.0.put(id, u8::MAX).is_none()
    }

    /// Notes a copy of `id` with `ttl` hops left.
    pub fn visit(&mut self, id: [u8; 16], ttl: u8) -> Visit {
        match self.0.get_mut(&id) {
            None => {
                self.0.put(id, ttl);
                Visit::New
            }
            Some(best) if *best < ttl => {
                *best = ttl;
                Visit::Further
            }
            Some(_) => Visit::Repeat,
        }
    }
}

// ---------------------------------------------------------------------------
// Routing table
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct PeerEntry {
    name: String,
    /// Listen address for direct neighbours.
    addr: Option<SocketAddr>,
    /// When IP traffic last arrived from this neighbour.
    ip_seen: Option<Instant>,
    /// Since when it has done so without a gap.
    ip_since: Option<Instant>,
    /// Open Bluetooth link to this neighbour (used while IP does not reach it).
    ble: Option<u32>,
    /// (radio, Meshtastic node) this peer was heard on: used while nothing faster reaches it.
    /// On a relayed peer it is a fallback for when the faster route goes away.
    lora: Option<(u32, u32)>,
    /// When LoRa last carried something from this peer.
    lora_seen: Option<Instant>,
    /// The next hop said its route to this peer crosses LoRa (routed peers only).
    slow: bool,
    /// Next-hop neighbour for routed peers (`None` = direct).
    via: Option<String>,
    /// Node just before this peer on the route, when the next hop told us (routed peers only).
    parent: Option<String>,
    hops: u8,
    last_seen: Instant,
    last_seen_epoch: u64,
    first_seen_epoch: u64,
    meta: DeviceMeta,
    status: PeerStatus,
    /// Smoothed BLE RSSI (dBm) and when it was last measured.
    rssi: i16,
    rssi_at: Option<Instant>,
    /// RSSI value last reported to the UI and when (for throttling / staleness).
    rssi_emitted: i16,
    rssi_emitted_at: Option<Instant>,
    /// Smoothed round-trip time in milliseconds.
    rtt_ms: Option<f32>,
}

impl PeerEntry {
    fn new(name: String, addr: Option<SocketAddr>, via: Option<String>, hops: u8, now: Instant, epoch: u64) -> Self {
        Self {
            name,
            addr,
            ip_seen: None,
            ip_since: None,
            ble: None,
            lora: None,
            lora_seen: None,
            slow: false,
            via,
            parent: None,
            hops,
            last_seen: now,
            last_seen_epoch: epoch,
            first_seen_epoch: epoch,
            meta: DeviceMeta::default(),
            status: PeerStatus::default(),
            rssi: RSSI_UNKNOWN,
            rssi_at: None,
            rssi_emitted: RSSI_UNKNOWN,
            rssi_emitted_at: None,
            rtt_ms: None,
        }
    }

    /// LoRa heard this peer recently enough to fall back to it.
    fn lora_alive(&self, now: Instant) -> bool {
        self.lora.is_some() && self.lora_seen.is_some_and(|t| now.saturating_duration_since(t) <= SLOW_PRUNE)
    }

    /// A relayed peer whose route went away becomes a LoRa neighbour.
    fn fall_back_to_lora(&mut self) {
        self.via = None;
        self.parent = None;
        self.slow = false;
        self.hops = 1;
        self.addr = None;
        self.ip_seen = None;
        if let Some(t) = self.lora_seen {
            self.last_seen = t;
        }
    }

    /// RSSI as it should be shown now: unknown for relayed peers or stale readings.
    fn effective_rssi(&self, now: Instant) -> i16 {
        match self.rssi_at {
            Some(at) if self.via.is_none() && now.saturating_duration_since(at) <= RSSI_STALE => self.rssi,
            _ => RSSI_UNKNOWN,
        }
    }
}

/// Cost of reaching a neighbour over `link`: Wi-Fi beats Bluetooth beats LoRa.
fn link_cost(link: &LinkTarget) -> u8 {
    match link {
        LinkTarget::Tcp(_) => 0,
        LinkTarget::Ble(_) => 1,
        LinkTarget::Lora { .. } | LinkTarget::LoraCast(_) => 2,
    }
}

/// 0–3 bars for how well a peer is reached: the weakest of its first hop (Wi-Fi is strong,
/// Bluetooth goes by signal strength, LoRa is weak), its hop count, a LoRa crossing and the
/// round-trip time. 0 = no route.
pub fn signal_bars(first_hop: Option<(LinkTarget, i16)>, hops: u8, slow: bool, rtt_ms: Option<f32>) -> u8 {
    let link = match first_hop {
        None => return 0,
        Some((LinkTarget::Tcp(_), _)) => 3,
        Some((LinkTarget::Ble(_), rssi)) if rssi == RSSI_UNKNOWN => 2,
        Some((LinkTarget::Ble(_), rssi)) if rssi >= -70 => 3,
        Some((LinkTarget::Ble(_), rssi)) if rssi >= -85 => 2,
        Some((LinkTarget::Ble(_), _)) => 1,
        Some((LinkTarget::Lora { .. } | LinkTarget::LoraCast(_), _)) => 1,
    };
    let route = match hops {
        0 | 1 => 3,
        2 | 3 => 2,
        _ => 1,
    };
    let lora = if slow { 1 } else { 3 };
    let rtt = match rtt_ms {
        Some(ms) if ms > 1500.0 => 1,
        Some(ms) if ms > 400.0 => 2,
        _ => 3,
    };
    link.min(route).min(lora).min(rtt)
}

/// What the diagnostics screen shows about one peer's route.
pub struct RouteDiag {
    pub id: String,
    pub name: String,
    /// How it is reached, in words.
    pub route: String,
    pub heard: Duration,
    pub ip_heard: Option<Duration>,
    pub lora_heard: Option<Duration>,
    pub addr: Option<SocketAddr>,
    pub bars: u8,
    pub rtt_ms: Option<f32>,
    pub rssi: i16,
}

/// True when `ip` is on one of the local IPv4 networks (`(address, netmask)`), or on this host.
fn on_local_net(ip: IpAddr, nets: &[(Ipv4Addr, Ipv4Addr)]) -> bool {
    match ip {
        IpAddr::V4(v4) if v4.is_loopback() => true,
        IpAddr::V4(v4) => nets
            .iter()
            .any(|(a, m)| u32::from(v4) & u32::from(*m) == u32::from(*a) & u32::from(*m)),
        IpAddr::V6(_) => true,
    }
}

/// The beacon interval a peer advertised; zero when unknown.
fn peer_beacon(e: &PeerEntry) -> Duration {
    Duration::from_secs(u64::from(e.status.beacon_secs.min(300)))
}

/// True while IP traffic from `e` is recent. The window is ours, stretched to two of the
/// peer's own beacons when it beacons slower than we do, so the two ends agree on whether IP
/// works and neither opens a Bluetooth link the other then closes.
fn ip_fresh_within(e: &PeerEntry, now: Instant, window: Duration) -> bool {
    let window = window.max(peer_beacon(e) * 2 + Duration::from_secs(5));
    e.addr.is_some() && e.ip_seen.is_some_and(|t| now.saturating_duration_since(t) <= window)
}

/// A Bluetooth link stays until IP has reached its neighbour for this long without a gap. Quick
/// Share's own Wi-Fi can last seconds, and a new Bluetooth link takes a minute or more.
const KEEP_BLE: Duration = Duration::from_secs(120);
/// A neighbour heard over IP this recently is still there, such as during a call.
const IP_JUST_HEARD: Duration = Duration::from_secs(2);

/// A whole list goes out at least this often, even when every update arrived.
const FULL_LIST_EVERY: u32 = 12;
/// A whole list asked for sooner than this after the last one waits for the next beat.
const FULL_LIST_GAP: Duration = Duration::from_secs(1);
/// Devices that still pass a flood on to a neighbour that should already have it.
const BACKUPS: usize = 2;

/// Whom a neighbour reaches, as it last told us.
struct HeardList {
    peers: HashMap<String, AnnouncedPeer>,
    at: Instant,
    /// Number of its last `Body::Routes`; None after a plain `Body::Announce`.
    seq: Option<u32>,
}

impl HeardList {
    /// The neighbour reaches `id` itself, over Wi-Fi or Bluetooth.
    fn direct(&self, id: &str) -> bool {
        self.peers.get(id).is_some_and(is_fast_direct)
    }
}

fn is_fast_direct(p: &AnnouncedPeer) -> bool {
    p.hops <= 1 && !p.slow
}

/// What we last told a 1.2.0+ neighbour: each entry's hash, to send only the changes.
struct SentList {
    seq: u32,
    entries: HashMap<String, u64>,
    link: LinkTarget,
    updates: u32,
    full_at: Instant,
}

/// The next `Body::Routes` for a neighbour.
#[derive(Debug, PartialEq)]
pub struct RoutesUpdate {
    pub seq: u32,
    pub reset: bool,
    pub changed: Vec<AnnouncedPeer>,
    pub gone: Vec<String>,
}

fn wire_hash(p: &AnnouncedPeer) -> u64 {
    fnv(&[&rmp_serde::to_vec(p).unwrap_or_default()])
}

/// A hash every device works out the same way (FNV-1a with a final mix), to share out work
/// without talking about it.
fn fnv(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in parts.iter().flat_map(|p| p.iter()) {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
    }
    h = (h ^ (h >> 33)).wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^ (h >> 33)
}

pub struct RoutingTable {
    /// The last list from each direct neighbour.
    heard: HashMap<String, HeardList>,
    /// What each 1.2.0+ neighbour was last told.
    sent: HashMap<String, SentList>,
    local_id: String,
    peers: HashMap<String, PeerEntry>,
    /// IP traffic older than this no longer counts as a working IP path.
    ip_window: Duration,
    /// Peers whose shown route changed outside an upsert (a lost route fell back to LoRa).
    changed: Vec<String>,
}

impl RoutingTable {
    pub fn new(local_id: &str) -> Self {
        Self {
            heard: HashMap::new(),
            sent: HashMap::new(),
            local_id: local_id.to_string(),
            peers: HashMap::new(),
            ip_window: Duration::from_secs(10),
            changed: Vec::new(),
        }
    }

    /// Info for peers whose route changed during `prune` or a dropped link.
    pub fn take_changed(&mut self) -> Vec<PeerInfo> {
        let ids = std::mem::take(&mut self.changed);
        let now = Instant::now();
        ids.iter().filter_map(|id| self.emit(id, now)).collect()
    }

    pub fn set_ip_window(&mut self, window: Duration) {
        self.ip_window = window;
    }

    fn ip_fresh(&self, e: &PeerEntry, now: Instant) -> bool {
        ip_fresh_within(e, now, self.ip_window)
    }

    /// How to reach a direct neighbour: IP while it works, else Bluetooth, else LoRa, else IP
    /// that went quiet.
    fn link_of(&self, e: &PeerEntry, now: Instant) -> Option<LinkTarget> {
        if e.via.is_some() {
            return None;
        }
        match (e.addr, e.ble, e.lora) {
            (Some(a), _, _) if self.ip_fresh(e, now) => Some(LinkTarget::Tcp(a)),
            (_, Some(b), _) => Some(LinkTarget::Ble(b)),
            (_, None, Some((radio, node))) => Some(LinkTarget::Lora { radio, node }),
            (Some(a), None, None) => Some(LinkTarget::Tcp(a)),
            (None, None, None) => None,
        }
    }

    /// True when the direct neighbour is reached over LoRa.
    fn on_lora(&self, e: &PeerEntry, now: Instant) -> bool {
        matches!(self.link_of(e, now), Some(LinkTarget::Lora { .. }))
    }

    /// True when the route to `e` crosses LoRa: it is a LoRa neighbour, the next hop is one, or
    /// the next hop said so.
    fn slow_entry(&self, e: &PeerEntry, now: Instant) -> bool {
        match &e.via {
            None => self.on_lora(e, now),
            Some(v) => e.slow || self.peers.get(v).is_some_and(|n| self.on_lora(n, now)),
        }
    }

    /// Whether the route to `id` crosses LoRa (sessions and retries then wait longer).
    pub fn is_slow(&self, id: &str) -> bool {
        self.peers.get(id).is_some_and(|e| self.slow_entry(e, Instant::now()))
    }

    /// How long `e` lasts without news: LoRa neighbours, and peers behind one, are only heard
    /// every few minutes.
    fn expiry(&self, e: &PeerEntry, now: Instant, timeout: Duration) -> Duration {
        let behind_lora = match &e.via {
            None => self.on_lora(e, now),
            Some(v) => self.peers.get(v).is_some_and(|n| self.on_lora(n, now)),
        };
        if behind_lora {
            SLOW_PRUNE.max(timeout)
        } else if e.via.is_none() {
            // A neighbour that beacons slower than we do is heard less often.
            timeout.max(peer_beacon(e) * 3)
        } else {
            timeout
        }
    }

    /// The peer heard as Meshtastic node `node` on `radio`.
    pub fn lora_peer(&self, radio: u32, node: u32) -> Option<String> {
        self.peers.iter().find(|(_, e)| e.lora == Some((radio, node))).map(|(id, _)| id.clone())
    }

    /// Peers reached directly over `radio` now.
    pub fn lora_count(&self, radio: u32) -> usize {
        let now = Instant::now();
        self.peers
            .values()
            .filter(|e| matches!(self.link_of(e, now), Some(LinkTarget::Lora { radio: r, .. }) if r == radio))
            .count()
    }

    pub fn direct_link(&self, id: &str) -> Option<LinkTarget> {
        self.peers.get(id).and_then(|e| self.link_of(e, Instant::now()))
    }

    /// Bluetooth links some neighbour uses.
    pub fn ble_in_use(&self) -> std::collections::HashSet<u32> {
        self.peers.values().filter_map(|e| e.ble).collect()
    }

    /// The app version the peer reported.
    pub fn app_of(&self, id: &str) -> Option<&str> {
        self.peers.get(id).map(|e| e.meta.app.as_str())
    }

    /// The neighbour's last IP address, working or not.
    pub fn ip_of(&self, id: &str) -> Option<std::net::IpAddr> {
        self.peers.get(id).and_then(|e| e.addr).map(|a| a.ip())
    }

    /// The Bluetooth link open to `id`, if any.
    pub fn ble_link(&self, id: &str) -> Option<u32> {
        self.peers.get(id).and_then(|e| e.ble)
    }

    /// Hops to `id` (1 = direct neighbour).
    pub fn hops_of(&self, id: &str) -> Option<u8> {
        self.peers.get(id).map(|e| e.hops)
    }

    /// Whether a call to routed peer `id` can be relayed (see `RelayCall`).
    pub fn relay_call(&self, id: &str) -> RelayCall {
        let now = Instant::now();
        let Some(e) = self.peers.get(id) else { return RelayCall::No };
        let Some(via) = e.via.as_deref() else { return RelayCall::No };
        if self.slow_entry(e, now) {
            return RelayCall::No;
        }
        if e.hops > MAX_VOICE_HOPS {
            return RelayCall::TooFar;
        }
        let Some(hop) = self.peers.get(via) else { return RelayCall::No };
        if !matches!(self.link_of(hop, now), Some(LinkTarget::Tcp(_) | LinkTarget::Ble(_))) {
            return RelayCall::No;
        }
        if !understands_groups(&e.meta.app) || !understands_groups(&hop.meta.app) {
            return RelayCall::NeedsUpdate;
        }
        // Every relay we know of on the way must pass voice on too.
        let mut cur = e.parent.clone();
        for _ in 0..MAX_HOPS {
            let Some(p) = cur.as_deref().filter(|p| !p.is_empty()).and_then(|p| self.peers.get(p)) else { break };
            if !understands_groups(&p.meta.app) {
                return RelayCall::NeedsUpdate;
            }
            if p.via.is_none() {
                break;
            }
            cur = p.parent.clone();
        }
        RelayCall::Ok
    }

    /// True when the platform should open a Bluetooth link to the device whose advert carries
    /// `prefix`: no direct neighbour with that id prefix has working IP or a Bluetooth link.
    pub fn ble_wanted(&self, prefix: &str) -> bool {
        let p = prefix.trim().to_ascii_lowercase();
        if p.len() < 8 || !p.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        let now = Instant::now();
        !self
            .peers
            .iter()
            .any(|(id, e)| id.starts_with(&p) && e.via.is_none() && (e.ble.is_some() || self.ip_fresh(e, now)))
    }

    pub fn info(&self, id: &str) -> Option<PeerInfo> {
        self.info_at(id, Instant::now())
    }

    fn info_at(&self, id: &str, now: Instant) -> Option<PeerInfo> {
        let e = self.peers.get(id)?;
        let link = self.link_of(e, now);
        let (ip, port) = match link {
            Some(LinkTarget::Tcp(a)) => (a.ip().to_string(), a.port()),
            _ => (String::new(), 0),
        };
        let link_kind = match link {
            Some(LinkTarget::Ble(_)) => LinkKind::Bluetooth,
            Some(LinkTarget::Lora { .. } | LinkTarget::LoraCast(_)) => LinkKind::Lora,
            _ if e.via.is_some() => LinkKind::Relayed,
            _ => LinkKind::Ip,
        };
        let slow_route = self.slow_entry(e, now);
        let rssi = e.effective_rssi(now);
        let signal_bars = signal_bars(self.first_hop(e, now), e.hops, slow_route, e.rtt_ms);
        let mut info = PeerInfo {
            peer_id: id.to_string(),
            display_name: e.name.clone(),
            ip_address: ip,
            port,
            hop_count: e.hops,
            route_parent: self.route_parent(e),
            link_kind,
            slow_route,
            last_seen_epoch: e.last_seen_epoch,
            first_seen_epoch: e.first_seen_epoch,
            device_brand: e.meta.brand.clone(),
            device_model: e.meta.model.clone(),
            os_version: e.meta.os.clone(),
            app_version: e.meta.app.clone(),
            rssi_dbm: rssi,
            estimated_meters: rssi_to_meters(rssi),
            battery_percent: e.status.battery,
            battery_charging: e.status.charging,
            beacon_interval_secs: e.status.beacon_secs,
            network_mode: e.status.net.clone(),
            direct_neighbors: e.status.direct,
            reachable_peers: e.status.reach,
            sound_mode: SoundMode::from_wire(e.status.sound),
            volume_percent: e.status.volume,
            signal_bars,
            status: Default::default(),
            avatar: e.status.avatar,
        };
        info.status = crate::labels::peer_status_with(&info, self.relay_call(id));
        Some(info)
    }

    /// The link to the first hop towards `e`, with that neighbour's Bluetooth signal.
    fn first_hop(&self, e: &PeerEntry, now: Instant) -> Option<(LinkTarget, i16)> {
        let n = match &e.via {
            None => e,
            Some(v) => self.peers.get(v)?,
        };
        self.link_of(n, now).map(|l| (l, n.effective_rssi(now)))
    }

    /// The signal bars `id` shows now.
    pub fn bars(&self, id: &str) -> u8 {
        self.info(id).map_or(0, |i| i.signal_bars)
    }

    /// Everything the diagnostics screen shows, for every peer.
    pub fn diagnostics(&self, now: Instant) -> Vec<RouteDiag> {
        let name_of = |id: &str| self.peers.get(id).map_or_else(|| id.chars().take(8).collect(), |e| e.name.clone());
        self.peers
            .iter()
            .map(|(id, e)| {
                let route = match (&e.via, self.link_of(e, now)) {
                    (Some(v), _) => {
                        let lora = if self.slow_entry(e, now) { ", crosses LoRa" } else { "" };
                        format!("via {} ({} hops{lora})", name_of(v), e.hops)
                    }
                    (None, Some(LinkTarget::Tcp(a))) if self.ip_fresh(e, now) => format!("Wi-Fi {a}"),
                    (None, Some(LinkTarget::Tcp(a))) => format!("Wi-Fi {a} (quiet)"),
                    (None, Some(LinkTarget::Ble(b))) => format!("Bluetooth link {b}"),
                    (None, Some(LinkTarget::Lora { radio, node })) => format!("LoRa radio {radio}, node !{node:08x}"),
                    (None, Some(LinkTarget::LoraCast(radio))) => format!("LoRa radio {radio}"),
                    (None, None) => "no route".to_string(),
                };
                let ago = |t: Instant| now.saturating_duration_since(t);
                RouteDiag {
                    id: id.clone(),
                    name: e.name.clone(),
                    route,
                    heard: ago(e.last_seen),
                    ip_heard: e.ip_seen.map(ago),
                    lora_heard: e.lora_seen.map(ago),
                    addr: if e.via.is_none() { e.addr } else { None },
                    bars: signal_bars(self.first_hop(e, now), e.hops, self.slow_entry(e, now), e.rtt_ms),
                    rtt_ms: e.rtt_ms,
                    rssi: e.effective_rssi(now),
                }
            })
            .collect()
    }

    /// `info()` for a change that is about to be reported, remembering what the UI was shown.
    fn emit(&mut self, id: &str, now: Instant) -> Option<PeerInfo> {
        if let Some(e) = self.peers.get_mut(id) {
            e.rssi_emitted = e.effective_rssi(now);
            e.rssi_emitted_at = Some(now);
        }
        self.info_at(id, now)
    }

    /// The node just before `e` on its route: the reported parent while it is still a closer
    /// peer we know (so the chain always ends at a direct neighbour), else the next hop.
    fn route_parent(&self, e: &PeerEntry) -> String {
        let Some(via) = &e.via else { return String::new() };
        e.parent
            .as_ref()
            .filter(|p| self.peers.get(p.as_str()).is_some_and(|pe| pe.hops < e.hops))
            .unwrap_or(via)
            .clone()
    }

    /// Direct neighbours and all reachable peers (self-reported in our status).
    pub fn counts(&self) -> (u16, u16) {
        let direct = self.peers.values().filter(|e| e.via.is_none()).count();
        (direct.min(u16::MAX as usize) as u16, self.peers.len().min(u16::MAX as usize) as u16)
    }

    pub fn rtt_ms(&self, id: &str) -> Option<f32> {
        self.peers.get(id).and_then(|e| e.rtt_ms)
    }

    pub fn record_rtt(&mut self, id: &str, sample_ms: f32) {
        if let Some(e) = self.peers.get_mut(id) {
            e.rtt_ms = Some(smooth_rtt(e.rtt_ms, sample_ms));
        }
    }

    /// Resolves a BLE sighting to a direct neighbour: full PeerID, "ip:port", or a unique
    /// hex prefix (≥ 8 chars, as carried in BLE adverts). Ambiguous prefixes resolve to nothing.
    fn resolve_direct(&self, peer_ref: &str) -> Option<String> {
        let r = peer_ref.trim().to_ascii_lowercase();
        if let Ok(addr) = r.parse::<SocketAddr>() {
            return self
                .peers
                .iter()
                .find(|(_, e)| e.via.is_none() && e.addr == Some(addr))
                .map(|(id, _)| id.clone());
        }
        if r.len() < 8 || !r.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut hits = self.peers.iter().filter(|(id, e)| e.via.is_none() && id.starts_with(&r));
        let first = hits.next()?;
        if hits.next().is_some() {
            return None;
        }
        Some(first.0.clone())
    }

    /// The direct neighbour listening at `addr`: (id, name, IP heard from it lately).
    pub fn ip_neighbor_at(&self, addr: SocketAddr) -> Option<(String, String, bool)> {
        let now = Instant::now();
        self.peers
            .iter()
            .find(|(_, e)| e.via.is_none() && e.addr == Some(addr))
            .map(|(id, e)| (id.clone(), e.name.clone(), self.ip_fresh(e, now)))
    }

    /// What to record for a peer whose hello came over LoRa (which leaves out device details
    /// and status): what we already know of it, else what the hello says.
    pub fn lora_hello_details(&self, id: &str, meta: &DeviceMeta, status: &PeerStatus) -> (DeviceMeta, PeerStatus) {
        match self.peers.get(id) {
            Some(e) if !e.meta.app.is_empty() => {
                let mut m = e.meta.clone();
                if !meta.app.is_empty() {
                    m.app = meta.app.clone();
                }
                (m, e.status.clone())
            }
            _ => (meta.clone(), status.clone()),
        }
    }

    /// Feeds a raw BLE RSSI sample. Returns updated info only when the change is worth showing
    /// (≥ 2 dB or a different distance bucket, at most every 2 s per peer).
    pub fn update_rssi(&mut self, peer_ref: &str, raw_dbm: i16, now: Instant) -> Option<PeerInfo> {
        let id = self.resolve_direct(peer_ref)?;
        let e = self.peers.get_mut(&id)?;
        let prev = e.effective_rssi(now);
        e.rssi = smooth_rssi(prev, raw_dbm);
        e.rssi_at = Some(now);
        let shown = e.rssi_emitted;
        let due = e
            .rssi_emitted_at
            .map(|t| now.saturating_duration_since(t) >= RSSI_EMIT_INTERVAL)
            .unwrap_or(true);
        // The first reading (unknown → known) is shown at once; later ones are throttled.
        let first = shown == RSSI_UNKNOWN;
        let moved = (e.rssi - shown).abs() >= 2
            || distance_bucket(rssi_to_meters(e.rssi)) != distance_bucket(rssi_to_meters(shown));
        if first || (due && moved) {
            self.emit(&id, now)
        } else {
            None
        }
    }

    pub fn list(&self) -> Vec<PeerInfo> {
        let mut v: Vec<PeerInfo> = self.peers.keys().filter_map(|id| self.info(id)).collect();
        v.sort_by(|a, b| {
            a.hop_count
                .cmp(&b.hop_count)
                .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
        });
        v
    }

    pub fn contains(&self, id: &str) -> bool {
        self.peers.contains_key(id)
    }

    /// The neighbour's IP address while IP is how we reach it.
    #[cfg(test)]
    pub fn direct_addr(&self, id: &str) -> Option<SocketAddr> {
        match self.direct_link(id) {
            Some(LinkTarget::Tcp(a)) => Some(a),
            _ => None,
        }
    }

    /// `upsert_link` over IP, returning (changed info, newly direct).
    #[cfg(test)]
    pub fn upsert_direct(
        &mut self,
        id: &str,
        name: &str,
        meta: &DeviceMeta,
        status: &PeerStatus,
        addr: SocketAddr,
        now: Instant,
    ) -> (Option<PeerInfo>, bool) {
        let u = self.upsert_link(id, name, meta, status, DirectLink::Ip(addr), now);
        (u.info, u.is_new)
    }

    /// Records a directly reachable neighbour and how its hello arrived. IP replaces Bluetooth:
    /// a Bluetooth link is only kept while IP does not reach the peer. LoRa is kept as a
    /// fallback, and never replaces a faster relayed route.
    pub fn upsert_link(
        &mut self,
        id: &str,
        name: &str,
        meta: &DeviceMeta,
        status: &PeerStatus,
        link: DirectLink,
        now: Instant,
    ) -> DirectUpdate {
        if id == self.local_id {
            return DirectUpdate::default();
        }
        let mut lost = Vec::new();
        if let DirectLink::Lora { radio, node } = link {
            // A Meshtastic node number names one device at a time.
            let stale: Vec<String> = self
                .peers
                .iter()
                .filter(|(other, e)| other.as_str() != id && e.lora == Some((radio, node)))
                .map(|(other, _)| other.clone())
                .collect();
            for other in stale {
                if let Some(e) = self.peers.get_mut(&other) {
                    e.lora = None;
                    if e.via.is_none() && e.addr.is_none() && e.ble.is_none() {
                        self.peers.remove(&other);
                        lost.push(other);
                    }
                }
            }
            if !lost.is_empty() {
                self.remove_orphans(&mut lost, now);
            }
            let relayed_fast = self.peers.get(id).is_some_and(|e| e.via.is_some() && !self.slow_entry(e, now));
            if relayed_fast {
                if let Some(e) = self.peers.get_mut(id) {
                    e.lora = Some((radio, node));
                    e.lora_seen = Some(now);
                }
                return DirectUpdate { lost, ..DirectUpdate::default() };
            }
        }
        let name = clean_name(name);
        let meta = meta.sanitized();
        let status = status.sanitized();
        let epoch = now_epoch();
        let ip_window = self.ip_window;
        let fresh = |e: &PeerEntry| ip_fresh_within(e, now, ip_window);
        let before = self.peers.get(id).and_then(|e| self.link_of(e, now));
        let mut close_ble = None;
        let (mut changed, is_new) = match self.peers.get_mut(id) {
            Some(e) if e.via.is_none() => {
                let mut changed = false;
                if e.meta != meta {
                    e.meta = meta;
                    changed = true;
                }
                let status = status.keep_avatar(&e.status);
                if e.status != status {
                    e.status = status;
                    changed = true;
                }
                // A BLE reading went stale since the UI last saw it → report "unknown".
                if e.effective_rssi(now) != e.rssi_emitted {
                    changed = true;
                }
                match link {
                    DirectLink::Ip(addr) => {
                        let new_loop = addr.ip().is_loopback();
                        let old_loop = e.addr.map(|a| a.ip().is_loopback()).unwrap_or(true);
                        // Prefer routable addresses over loopback for same-host peers.
                        if e.addr != Some(addr) && (!new_loop || old_loop) {
                            e.addr = Some(addr);
                            changed = true;
                        }
                        if !fresh(e) {
                            e.ip_since = Some(now);
                        }
                        e.ip_seen = Some(now);
                        if e.ip_since.is_some_and(|t| now.saturating_duration_since(t) >= KEEP_BLE) {
                            close_ble = e.ble.take();
                            changed |= close_ble.is_some();
                        }
                    }
                    DirectLink::Ble(b) => {
                        if e.ble != Some(b) {
                            // A replaced link is closed by the caller, which chose between them.
                            e.ble = Some(b);
                            changed = true;
                            // A device opens a link when IP doesn't reach the other one. If we still
                            // count on IP, its Wi-Fi has just gone, and it knows first. If IP does
                            // work, the next traffic says so, and the link closes after KEEP_BLE.
                            if e.ip_seen.is_some_and(|t| now.saturating_duration_since(t) >= IP_JUST_HEARD) {
                                e.ip_seen = None;
                            }
                        }
                    }
                    DirectLink::Lora { radio, node } => {
                        e.lora = Some((radio, node));
                        e.lora_seen = Some(now);
                    }
                }
                if e.name != name {
                    e.name = name;
                    changed = true;
                }
                e.last_seen = now;
                e.last_seen_epoch = epoch;
                (changed, false)
            }
            Some(e) => {
                // Previously relayed peer is now a direct neighbour: keep its history fields.
                match link {
                    DirectLink::Ip(addr) => {
                        e.addr = Some(addr);
                        e.ip_seen = Some(now);
                        e.ip_since = Some(now);
                    }
                    DirectLink::Ble(b) => {
                        e.addr = None;
                        e.ip_seen = None;
                        e.ble = Some(b);
                    }
                    DirectLink::Lora { radio, node } => {
                        e.addr = None;
                        e.ip_seen = None;
                        e.lora = Some((radio, node));
                        e.lora_seen = Some(now);
                    }
                }
                e.via = None;
                e.parent = None;
                e.slow = false;
                e.hops = 1;
                e.name = name;
                e.meta = meta;
                e.status = status.keep_avatar(&e.status);
                e.last_seen = now;
                e.last_seen_epoch = epoch;
                (true, true)
            }
            None => {
                let mut e = PeerEntry::new(name, None, None, 1, now, epoch);
                match link {
                    DirectLink::Ip(addr) => {
                        e.addr = Some(addr);
                        e.ip_seen = Some(now);
                        e.ip_since = Some(now);
                    }
                    DirectLink::Ble(b) => e.ble = Some(b),
                    DirectLink::Lora { radio, node } => {
                        e.lora = Some((radio, node));
                        e.lora_seen = Some(now);
                    }
                }
                e.meta = meta;
                e.status = status;
                self.peers.insert(id.to_string(), e);
                (true, true)
            }
        };
        let after = self.peers.get(id).and_then(|e| self.link_of(e, now));
        // Moving between IP, Bluetooth and LoRa changes what the UI shows.
        if before.map(|l| std::mem::discriminant(&l)) != after.map(|l| std::mem::discriminant(&l)) {
            changed = true;
        }
        DirectUpdate {
            info: if changed { self.emit(id, now) } else { None },
            is_new,
            close_ble,
            lost,
        }
    }

    /// Traffic arrived from a direct neighbour (`ip`: over IP rather than Bluetooth).
    pub fn touch_direct(&mut self, id: &str, ip: bool, now: Instant) {
        let ip_window = self.ip_window;
        if let Some(e) = self.peers.get_mut(id) {
            if e.via.is_none() {
                e.last_seen = now;
                e.last_seen_epoch = now_epoch();
                if ip && e.addr.is_some() {
                    if !ip_fresh_within(e, now, ip_window) {
                        e.ip_since = Some(now);
                    }
                    e.ip_seen = Some(now);
                }
            }
        }
    }

    /// Something arrived over LoRa from Meshtastic node `node` on `radio`.
    pub fn touch_lora(&mut self, radio: u32, node: u32, now: Instant) {
        if let Some(e) = self.peers.values_mut().find(|e| e.lora == Some((radio, node))) {
            e.lora_seen = Some(now);
        }
    }

    /// A Bluetooth link closed. Returns the peer it served, whether that peer is still reachable
    /// (its info, now over IP) and every peer lost with it.
    pub fn drop_ble(&mut self, link: u32, now: Instant) -> Option<(String, Option<PeerInfo>, Vec<String>)> {
        let id = self.peers.iter().find(|(_, e)| e.ble == Some(link)).map(|(id, _)| id.clone())?;
        let e = self.peers.get_mut(&id)?;
        e.ble = None;
        let mut lost = Vec::new();
        if e.addr.is_none() && e.lora.is_none() {
            self.peers.remove(&id);
            lost.push(id.clone());
            self.remove_orphans(&mut lost, now);
            return Some((id, None, lost));
        }
        let info = self.emit(&id, now);
        Some((id, info, lost))
    }

    /// A direct neighbour said goodbye on a link that is really its own: its TCP connection from
    /// its address (`ip`), or its Bluetooth link (`ble`). Removes it and everything routed through
    /// it, and returns its Bluetooth link to close and every peer lost.
    pub fn drop_departed(
        &mut self,
        id: &str,
        ip: Option<std::net::IpAddr>,
        ble: Option<u32>,
        now: Instant,
    ) -> Option<(Option<u32>, Vec<String>)> {
        let e = self.peers.get(id)?;
        let own_link = e.via.is_none()
            && (ip.is_some_and(|ip| e.addr.is_some_and(|a| a.ip() == ip)) || ble.is_some_and(|b| e.ble == Some(b)));
        if !own_link {
            return None;
        }
        let link = e.ble;
        self.peers.remove(id);
        let mut lost = vec![id.to_string()];
        self.remove_orphans(&mut lost, now);
        Some((link, lost))
    }

    /// Nothing listens at `addr` any more (the connection was refused): its neighbour is gone,
    /// unless Bluetooth or LoRa still reaches it, which then carries its traffic. Returns its new
    /// info in that case, and every peer lost.
    pub fn ip_refused(&mut self, addr: SocketAddr, now: Instant) -> Option<(Option<PeerInfo>, Vec<String>)> {
        let id = self
            .peers
            .iter()
            .find(|(_, e)| e.via.is_none() && e.addr == Some(addr))
            .map(|(id, _)| id.clone())?;
        let e = self.peers.get_mut(&id)?;
        if e.ble.is_some() || e.lora.is_some() {
            e.ip_seen = None;
            return Some((self.emit(&id, now), Vec::new()));
        }
        self.peers.remove(&id);
        let mut lost = vec![id];
        self.remove_orphans(&mut lost, now);
        Some((None, lost))
    }

    /// A connection to a neighbour's address failed or timed out: stop counting its IP as
    /// working, so Bluetooth or LoRa can take over (and a Bluetooth link may open). Its next IP
    /// traffic counts again. Returns its info when that changed how it is reached.
    pub fn ip_failed(&mut self, addr: SocketAddr, now: Instant) -> Option<PeerInfo> {
        let id = self
            .peers
            .iter()
            .find(|(_, e)| e.via.is_none() && e.addr == Some(addr) && e.ip_seen.is_some())
            .map(|(id, _)| id.clone())?;
        let before = self.peers.get(&id).and_then(|e| self.link_of(e, now));
        self.peers.get_mut(&id)?.ip_seen = None;
        let after = self.peers.get(&id).and_then(|e| self.link_of(e, now));
        (before != after).then(|| self.emit(&id, now)).flatten()
    }

    /// This device's networks changed to `nets` (`(address, netmask)`): neighbours whose
    /// address is on none of them can't be reached over IP any more. Returns the info of those
    /// now reached another way.
    pub fn ip_unroutable(&mut self, nets: &[(Ipv4Addr, Ipv4Addr)], now: Instant) -> Vec<PeerInfo> {
        let ids: Vec<String> = self
            .peers
            .iter()
            .filter(|(_, e)| {
                e.via.is_none() && e.ip_seen.is_some() && e.addr.is_some_and(|a| !on_local_net(a.ip(), nets))
            })
            .map(|(id, _)| id.clone())
            .collect();
        let mut changed = Vec::new();
        for id in ids {
            let before = self.peers.get(&id).and_then(|e| self.link_of(e, now));
            if let Some(e) = self.peers.get_mut(&id) {
                e.ip_seen = None;
            }
            let after = self.peers.get(&id).and_then(|e| self.link_of(e, now));
            if before != after {
                changed.extend(self.emit(&id, now));
            }
        }
        changed
    }

    /// A LoRa radio went away. Returns peers whose route changed and every peer lost with it.
    pub fn drop_lora(&mut self, radio: u32, now: Instant) -> (Vec<PeerInfo>, Vec<String>) {
        let ids: Vec<String> = self
            .peers
            .iter()
            .filter(|(_, e)| e.lora.is_some_and(|(r, _)| r == radio))
            .map(|(id, _)| id.clone())
            .collect();
        let mut lost = Vec::new();
        for id in ids {
            let Some(e) = self.peers.get_mut(&id) else { continue };
            e.lora = None;
            if e.via.is_some() {
                continue;
            }
            if e.addr.is_none() && e.ble.is_none() {
                self.peers.remove(&id);
                lost.push(id);
            } else {
                self.changed.push(id);
            }
        }
        self.remove_orphans(&mut lost, now);
        let changed = self.take_changed();
        (changed, lost)
    }

    /// Applies a neighbour's distance-vector announcement. Returns changed peers.
    pub fn apply_announce(
        &mut self,
        via: &str,
        list: &[AnnouncedPeer],
        via_status: Option<&PeerStatus>,
        now: Instant,
    ) -> Vec<PeerInfo> {
        if self.direct_link(via).is_none() {
            return Vec::new();
        }
        let peers = list.iter().take(MAX_ANNOUNCED).filter_map(|p| self.checked(via, p)).collect();
        self.heard.insert(via.to_string(), HeardList { peers, at: now, seq: None });
        self.apply_list(via, list, via_status, now)
    }

    /// An announced peer fit to keep: bounded, and not ourselves or the announcer.
    fn checked(&self, via: &str, p: &AnnouncedPeer) -> Option<(String, AnnouncedPeer)> {
        if p.id == self.local_id || p.id == via || !valid_peer_id(&p.id) {
            return None;
        }
        let kept = AnnouncedPeer {
            id: p.id.clone(),
            name: clean_name(&p.name),
            hops: p.hops,
            meta: p.meta.sanitized(),
            status: p.status.sanitized(),
            parent: if valid_peer_id(&p.parent) { p.parent.clone() } else { String::new() },
            slow: p.slow,
        };
        Some((p.id.clone(), kept))
    }

    /// A `Body::Routes` from neighbour `via`, put together with the earlier ones. None when one
    /// went missing: the caller asks for the whole list.
    pub fn apply_routes(
        &mut self,
        via: &str,
        update: &RoutesUpdate,
        via_status: Option<&PeerStatus>,
        now: Instant,
    ) -> Option<Vec<PeerInfo>> {
        if self.direct_link(via).is_none() {
            return Some(Vec::new());
        }
        let mut peers = if update.reset {
            HashMap::new()
        } else {
            let known = self.heard.get(via).and_then(|h| h.seq);
            if known.map(|s| s.wrapping_add(1)) != Some(update.seq) {
                return None;
            }
            self.heard.remove(via)?.peers
        };
        for id in &update.gone {
            peers.remove(id);
        }
        for p in update.changed.iter().take(MAX_ANNOUNCED) {
            if let Some((id, p)) = self.checked(via, p) {
                if peers.len() < MAX_ANNOUNCED || peers.contains_key(&id) {
                    peers.insert(id, p);
                }
            }
        }
        let list: Vec<AnnouncedPeer> = peers.values().cloned().collect();
        self.heard.insert(via.to_string(), HeardList { peers, at: now, seq: Some(update.seq) });
        Some(self.apply_list(via, &list, via_status, now))
    }

    /// What to tell 1.2.0+ neighbour `neighbor` on this beat: the changes, or the whole list on a
    /// new link, after `forget_sent`, and every `FULL_LIST_EVERY` updates.
    pub fn routes_for(&mut self, neighbor: &str, link: LinkTarget, now: Instant) -> RoutesUpdate {
        let list = self.announce_for(neighbor);
        let hashes: HashMap<String, u64> = list.iter().map(|p| (p.id.clone(), wire_hash(p))).collect();
        let last = self.sent.remove(neighbor);
        let seq = last.as_ref().map_or(1, |l| l.seq.wrapping_add(1));
        let same = last.filter(|l| l.link == link && l.updates + 1 < FULL_LIST_EVERY);
        let (update, updates, full_at) = match same {
            Some(l) => {
                let changed = list.into_iter().filter(|p| l.entries.get(&p.id) != hashes.get(&p.id)).collect();
                let gone = l.entries.keys().filter(|id| !hashes.contains_key(*id)).cloned().collect();
                (RoutesUpdate { seq, reset: false, changed, gone }, l.updates + 1, l.full_at)
            }
            None => (RoutesUpdate { seq, reset: true, changed: list, gone: Vec::new() }, 0, now),
        };
        self.sent.insert(neighbor.to_string(), SentList { seq, entries: hashes, link, updates, full_at });
        update
    }

    /// `neighbor` needs the whole list next time. True when it may have it right away.
    pub fn forget_sent(&mut self, neighbor: &str, now: Instant) -> bool {
        match self.sent.get_mut(neighbor) {
            Some(s) => {
                s.updates = FULL_LIST_EVERY;
                now.saturating_duration_since(s.full_at) >= FULL_LIST_GAP
            }
            None => true,
        }
    }

    /// The list of direct neighbour `id`, while it is recent: two of its beats.
    fn fresh_list(&self, id: &str, now: Instant) -> Option<&HeardList> {
        let e = self.peers.get(id).filter(|e| e.via.is_none() && !self.on_lora(e, now))?;
        let window = peer_beacon(e) * 2 + Duration::from_secs(1);
        self.heard.get(id).filter(|h| now.saturating_duration_since(h.at) <= window)
    }

    /// Whether flood `msg` that came from neighbour `from` can skip neighbour `to`: both say they
    /// reach each other directly, so `from` already sent it there, and `BACKUPS` other devices
    /// that both of them reach are picked (by hash) to send it once more. Anything unclear: no.
    pub fn flood_covered(&self, msg: &[u8], from: &str, to: &str, now: Instant) -> bool {
        let Some((f, t)) = self.linked(from, to, now) else { return false };
        let turn = |id: &str| fnv(&[msg, id.as_bytes(), to.as_bytes()]);
        let mine = turn(&self.local_id);
        f.peers
            .values()
            .filter(|p| is_fast_direct(p) && p.id != to && t.direct(&p.id) && turn(&p.id) < mine)
            .take(BACKUPS)
            .count()
            == BACKUPS
    }

    /// Whether neighbour `from` sends its floods to neighbour `to` itself: both say they reach each
    /// other directly. Anything unclear: no.
    pub fn sends_itself(&self, from: &str, to: &str, now: Instant) -> bool {
        self.linked(from, to, now).is_some()
    }

    /// What two neighbours announced, when both say they reach each other directly.
    fn linked(&self, a: &str, b: &str, now: Instant) -> Option<(&HeardList, &HeardList)> {
        let (x, y) = (self.fresh_list(a, now)?, self.fresh_list(b, now)?);
        (x.direct(b) && y.direct(a)).then_some((x, y))
    }

    /// Our turn to put flood `msg` on `radio`'s LoRa mesh: 0 = now. The sender goes first when it
    /// is on that mesh itself, then the devices that Wi-Fi or Bluetooth reach, by hash.
    pub fn lora_turn(&self, msg: &[u8], src: &str, radio: u32, now: Instant) -> usize {
        let turn = |id: &str| fnv(&[msg, id.as_bytes()]);
        let mine = turn(&self.local_id);
        self.peers
            .iter()
            .filter(|(id, e)| {
                e.lora.is_some_and(|(r, _)| r == radio)
                    && e.lora_alive(now)
                    && !self.slow_entry(e, now)
                    && (id.as_str() == src || turn(id) < mine)
            })
            .count()
    }

    fn apply_list(
        &mut self,
        via: &str,
        list: &[AnnouncedPeer],
        via_status: Option<&PeerStatus>,
        now: Instant,
    ) -> Vec<PeerInfo> {
        self.touch_direct(via, false, now);
        let via_lora = self.peers.get(via).is_some_and(|n| self.on_lora(n, now));
        let cost_of = |t: &Self, v: &str| t.peers.get(v).and_then(|n| t.link_of(n, now)).map_or(u8::MAX, |l| link_cost(&l));
        let new_cost = cost_of(self, via);
        let epoch = now_epoch();
        let mut changed_ids = Vec::new();
        if let (Some(st), Some(e)) = (via_status, self.peers.get_mut(via)) {
            let st = st.sanitized().keep_avatar(&e.status);
            if e.status != st {
                e.status = st;
                changed_ids.push(via.to_string());
            }
        }
        for p in list.iter().take(MAX_ANNOUNCED) {
            if p.id == self.local_id || p.id == via || !valid_peer_id(&p.id) {
                continue;
            }
            let hops = p.hops.saturating_add(1);
            if hops > MAX_HOPS {
                continue;
            }
            let name = clean_name(&p.name);
            let meta = p.meta.sanitized();
            let status = p.status.sanitized();
            // The announcer's own neighbours hang off the announcer; deeper peers off the
            // node it named (unknown from older builds).
            let parent = if p.hops <= 1 {
                Some(via.to_string())
            } else {
                Some(p.parent.as_str())
                    .filter(|q| valid_peer_id(q) && *q != self.local_id && *q != p.id)
                    .map(str::to_string)
            };
            let new_slow = p.slow || via_lora;
            // (direct, slow) of what we have now.
            let existing = self.peers.get(&p.id).map(|e| (e.via.is_none(), self.slow_entry(e, now)));
            let old_cost = self.peers.get(&p.id).and_then(|e| e.via.as_deref()).map_or(u8::MAX, |v| cost_of(self, v));
            match (existing, self.peers.get_mut(&p.id)) {
                // A LoRa neighbour that a faster route now reaches: use the route, and keep
                // LoRa for when it goes.
                (Some((true, true)), Some(e)) if !new_slow => {
                    e.addr = None;
                    e.ip_seen = None;
                    e.via = Some(via.to_string());
                    e.parent = parent;
                    e.slow = false;
                    e.hops = hops;
                    e.name = name;
                    e.meta = meta;
                    e.status = status.keep_avatar(&e.status);
                    e.last_seen = now;
                    e.last_seen_epoch = epoch;
                    changed_ids.push(p.id.clone());
                }
                (Some((true, _)), _) => {}
                (Some((false, old_slow)), Some(e)) => {
                    // Fast routes beat slow ones, then fewer hops win, then a next hop on
                    // Wi-Fi beats one on Bluetooth.
                    if e.via.as_deref() == Some(via) || (new_slow, hops, new_cost) < (old_slow, e.hops, old_cost) {
                        let status = status.keep_avatar(&e.status);
                        let changed = e.hops != hops
                            || e.via.as_deref() != Some(via)
                            || e.parent != parent
                            || e.slow != p.slow
                            || e.name != name
                            || e.meta != meta
                            || e.status != status;
                        e.via = Some(via.to_string());
                        e.parent = parent;
                        e.slow = p.slow;
                        e.hops = hops;
                        e.name = name;
                        e.meta = meta;
                        e.status = status;
                        e.last_seen = now;
                        e.last_seen_epoch = epoch;
                        if changed {
                            changed_ids.push(p.id.clone());
                        }
                    }
                }
                _ => {
                    let mut e = PeerEntry::new(name, None, Some(via.to_string()), hops, now, epoch);
                    e.parent = parent;
                    e.slow = p.slow;
                    e.meta = meta;
                    e.status = status;
                    self.peers.insert(p.id.clone(), e);
                    changed_ids.push(p.id.clone());
                }
            }
        }
        changed_ids.iter().filter_map(|id| self.emit(id, now)).collect()
    }

    /// Removes expired entries (and routes through expired neighbours). Peers behind LoRa get
    /// `SLOW_PRUNE` instead of `timeout`.
    pub fn prune(&mut self, now: Instant, timeout: Duration) -> Vec<String> {
        let mut lost: Vec<String> = self
            .peers
            .iter()
            .filter(|(_, e)| now.saturating_duration_since(e.last_seen) > self.expiry(e, now, timeout))
            .map(|(id, _)| id.clone())
            .collect();
        lost.retain(|id| match self.peers.get_mut(id) {
            // Its route went quiet but LoRa still hears it.
            Some(e) if e.via.is_some() && e.lora_alive(now) => {
                e.fall_back_to_lora();
                self.changed.push(id.clone());
                false
            }
            _ => {
                self.peers.remove(id);
                true
            }
        });
        self.remove_orphans(&mut lost, now);
        let peers = &self.peers;
        let direct = |id: &String| peers.get(id).is_some_and(|e| e.via.is_none());
        self.heard.retain(|id, _| direct(id));
        self.sent.retain(|id, _| direct(id));
        lost
    }

    /// Removes routed peers whose next hop is no longer a reachable neighbour. One still heard
    /// on LoRa becomes a LoRa neighbour instead.
    fn remove_orphans(&mut self, lost: &mut Vec<String>, now: Instant) {
        loop {
            let orphaned: Vec<String> = self
                .peers
                .iter()
                .filter(|(_, e)| {
                    e.via
                        .as_ref()
                        .is_some_and(|v| self.peers.get(v).and_then(|n| self.link_of(n, now)).is_none())
                })
                .map(|(id, _)| id.clone())
                .collect();
            if orphaned.is_empty() {
                break;
            }
            for id in orphaned {
                match self.peers.get_mut(&id) {
                    Some(e) if e.lora_alive(now) => {
                        e.fall_back_to_lora();
                        self.changed.push(id);
                    }
                    _ => {
                        self.peers.remove(&id);
                        lost.push(id);
                    }
                }
            }
        }
    }

    /// (next-hop peer id, how to reach it) towards `dst`.
    pub fn next_hop(&self, dst: &str) -> Option<(String, LinkTarget)> {
        let e = self.peers.get(dst)?;
        match &e.via {
            None => self.link_of(e, Instant::now()).map(|l| (dst.to_string(), l)),
            Some(v) => self.direct_link(v).map(|l| (v.clone(), l)),
        }
    }

    pub fn neighbors(&self) -> Vec<(String, LinkTarget)> {
        let now = Instant::now();
        self.peers
            .iter()
            .filter_map(|(id, e)| self.link_of(e, now).map(|l| (id.clone(), l)))
            .collect()
    }

    pub fn neighbors_except(&self, exclude: Option<&str>) -> Vec<LinkTarget> {
        self.neighbors()
            .into_iter()
            .filter(|(id, _)| Some(id.as_str()) != exclude)
            .map(|(_, a)| a)
            .collect()
    }

    /// Distance vector for `neighbor`, with split horizon (routes learned from it are omitted).
    pub fn announce_for(&self, neighbor: &str) -> Vec<AnnouncedPeer> {
        let now = Instant::now();
        let with_parent = self.peers.get(neighbor).is_some_and(|n| supports_route_parent(&n.meta.app));
        let with_slow = self.peers.get(neighbor).is_some_and(|n| supports_slow(&n.meta.app));
        let with_avatar = self.peers.get(neighbor).is_some_and(|n| understands_v8(&n.meta.app));
        let mut v: Vec<AnnouncedPeer> = self
            .peers
            .iter()
            .filter(|(id, e)| id.as_str() != neighbor && e.via.as_deref() != Some(neighbor) && e.hops < MAX_HOPS)
            .map(|(id, e)| AnnouncedPeer {
                id: id.clone(),
                name: e.name.clone(),
                hops: e.hops,
                meta: e.meta.clone(),
                status: if with_avatar { e.status.clone() } else { e.status.clone().without_avatar() },
                // Only what we actually know: a 2-hop peer's parent is its next hop; deeper
                // ones need the parent our next hop reported (the next-hop fallback is a guess).
                parent: match (&e.via, &e.parent) {
                    (Some(v), _) if with_parent && e.hops == 2 => v.clone(),
                    (Some(_), Some(p)) if with_parent => p.clone(),
                    _ => String::new(),
                },
                slow: with_slow && self.slow_entry(e, now),
            })
            .collect();
        // In a crowd too big for one list, each device always leaves out the same others.
        v.sort_by_cached_key(|p| (p.hops, fnv(&[self.local_id.as_bytes(), p.id.as_bytes()])));
        v.truncate(MAX_ANNOUNCED);
        v
    }

    /// Compact distance vector for every TerraLink node on `radio`'s LoRa mesh at once: peers
    /// heard on that radio, or reached through one, are left out (split horizon for the
    /// segment); names are short and device details left off to save airtime.
    pub fn segment_announce(&self, radio: u32) -> Vec<AnnouncedPeer> {
        let now = Instant::now();
        let on_radio = |e: &PeerEntry| matches!(self.link_of(e, now), Some(LinkTarget::Lora { radio: r, .. }) if r == radio);
        let mut v: Vec<AnnouncedPeer> = self
            .peers
            .iter()
            .filter(|(_, e)| {
                e.hops < MAX_HOPS
                    && !on_radio(e)
                    && !e.via.as_ref().is_some_and(|v| self.peers.get(v).is_some_and(on_radio))
            })
            .map(|(id, e)| AnnouncedPeer {
                id: id.clone(),
                name: e.name.chars().take(SEGMENT_NAME_CHARS).collect(),
                hops: e.hops,
                meta: DeviceMeta::default(),
                status: PeerStatus::default(),
                parent: match (&e.via, &e.parent) {
                    (Some(v), _) if e.hops == 2 => v.clone(),
                    (Some(_), Some(p)) => p.clone(),
                    _ => String::new(),
                },
                slow: self.slow_entry(e, now),
            })
            .collect();
        v.sort_by(|a, b| a.hops.cmp(&b.hops).then_with(|| a.id.cmp(&b.id)));
        v.truncate(SEGMENT_ANNOUNCED);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pid(c: char) -> String {
        std::iter::repeat_n(c, 32).collect()
    }

    fn addr(port: u16) -> SocketAddr {
        SocketAddr::from(([10, 0, 0, 1], port))
    }

    fn ap(id: &str, name: &str, hops: u8) -> AnnouncedPeer {
        AnnouncedPeer { id: id.into(), name: name.into(), hops, ..Default::default() }
    }

    fn direct(t: &mut RoutingTable, id: &str, a: SocketAddr, now: Instant) -> Option<PeerInfo> {
        t.upsert_direct(id, "N", &DeviceMeta::default(), &PeerStatus::default(), a, now).0
    }

    fn ble(t: &mut RoutingTable, id: &str, link: u32, now: Instant) -> DirectUpdate {
        t.upsert_link(id, "N", &DeviceMeta::default(), &PeerStatus::default(), DirectLink::Ble(link), now)
    }

    #[test]
    fn bluetooth_neighbour_routes_and_relays() {
        let (a, b, c) = (pid('a'), pid('b'), pid('c'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        assert!(t.ble_wanted(&b[..8]));
        let u = ble(&mut t, &b, 7, now);
        assert!(u.is_new && u.close_ble.is_none());
        let info = u.info.unwrap();
        assert_eq!((info.link_kind, info.ip_address.as_str(), info.hop_count), (LinkKind::Bluetooth, "", 1));
        assert!(!t.ble_wanted(&b[..8]), "a link is already open");
        assert!(!t.ble_wanted("abc"), "prefix too short");
        assert_eq!(t.direct_link(&b), Some(LinkTarget::Ble(7)));
        assert_eq!(t.direct_addr(&b), None, "no IP to it: voice goes over the link");
        // Routes learned over Bluetooth work like any other.
        t.apply_announce(&b, &[ap(&c, "C", 1)], None, now);
        assert_eq!(t.next_hop(&c), Some((b.clone(), LinkTarget::Ble(7))));
        assert_eq!(t.info(&c).unwrap().link_kind, LinkKind::Relayed);
        assert_eq!(t.neighbors_except(None), vec![LinkTarget::Ble(7)]);
        assert_eq!(t.ble_in_use().into_iter().collect::<Vec<_>>(), vec![7]);
        // Losing the link loses the peer and everything behind it.
        let (id, info, mut lost) = t.drop_ble(7, now).unwrap();
        lost.sort();
        assert_eq!((id, info.is_none(), lost), (b.clone(), true, vec![b.clone(), c.clone()]));
        assert!(t.drop_ble(7, now).is_none());
    }

    #[test]
    fn ip_replaces_bluetooth() {
        let (a, b) = (pid('a'), pid('b'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        ble(&mut t, &b, 3, now);
        let ip = |t: &mut RoutingTable, secs: u64| {
            let at = now + Duration::from_secs(secs);
            t.upsert_link(&b, "N", &DeviceMeta::default(), &PeerStatus::default(), DirectLink::Ip(addr(2)), at)
        };
        let u = ip(&mut t, 0);
        assert!(!u.is_new && u.close_ble.is_none());
        assert_eq!(u.info.unwrap().link_kind, LinkKind::Ip);
        assert_eq!(t.direct_link(&b), Some(LinkTarget::Tcp(addr(2))), "IP carries the traffic at once");
        // The Bluetooth link goes once IP has lasted.
        for secs in (5..120).step_by(5) {
            assert_eq!(ip(&mut t, secs).close_ble, None, "{secs} s");
        }
        assert_eq!(t.ble_link(&b), Some(3));
        assert_eq!(ip(&mut t, 120).close_ble, Some(3));
        let now = now + Duration::from_secs(120);
        assert!(!t.ble_wanted(&b[..8]), "not while IP works");
        // The neighbour may open one all the same. IP was heard a moment ago, so it stays in use.
        assert_eq!(ble(&mut t, &b, 4, now).close_ble, None);
        assert_eq!(t.direct_link(&b), Some(LinkTarget::Tcp(addr(2))));
    }

    /// Its Wi-Fi went off. It knows at once; here that took until IP had been quiet for a minute,
    /// and its links were refused for as long.
    #[test]
    fn a_neighbour_that_lost_its_wifi_is_reached_over_its_new_link() {
        let (a, b) = (pid('a'), pid('b'));
        let start = Instant::now();
        let mut t = RoutingTable::new(&a);
        t.set_ip_window(Duration::from_secs(600));
        let at = |secs: u64| start + Duration::from_secs(secs);
        let ip = |t: &mut RoutingTable, secs: u64| {
            t.upsert_link(&b, "N", &DeviceMeta::default(), &PeerStatus::default(), DirectLink::Ip(addr(2)), at(secs))
        };
        for secs in (0..=200).step_by(5) {
            ip(&mut t, secs);
        }
        let u = ble(&mut t, &b, 3, at(203));
        assert_eq!(u.close_ble, None);
        assert_eq!(u.info.unwrap().link_kind, LinkKind::Bluetooth);
        assert_eq!(t.direct_link(&b), Some(LinkTarget::Ble(3)));
        // It was wrong: IP works. The link still goes only after that has lasted, and what arrives
        // on it meanwhile changes nothing.
        assert_eq!(ip(&mut t, 205).close_ble, None);
        assert_eq!(t.direct_link(&b), Some(LinkTarget::Tcp(addr(2))));
        ble(&mut t, &b, 3, at(210));
        assert_eq!(t.direct_link(&b), Some(LinkTarget::Tcp(addr(2))));
        for secs in (210..325).step_by(5) {
            assert_eq!(ip(&mut t, secs).close_ble, None, "{secs} s");
        }
        assert_eq!(ip(&mut t, 325).close_ble, Some(3));
    }

    /// Quick Share between two devices without a network: its own Wi-Fi is there for a moment.
    #[test]
    fn a_short_wifi_does_not_cost_the_bluetooth_link() {
        let (a, b) = (pid('a'), pid('b'));
        let start = Instant::now();
        let mut t = RoutingTable::new(&a);
        t.set_ip_window(Duration::from_secs(10));
        ble(&mut t, &b, 3, start);
        let ip = |t: &mut RoutingTable, secs: u64| {
            let at = start + Duration::from_secs(secs);
            t.upsert_link(&b, "N", &DeviceMeta::default(), &PeerStatus::default(), DirectLink::Ip(addr(2)), at)
        };
        assert_eq!(ip(&mut t, 1).close_ble, None);
        assert_eq!(t.direct_link(&b), Some(LinkTarget::Tcp(addr(2))));
        // That Wi-Fi is gone again: the link is still there and takes over at once.
        let info = t.ip_unroutable(&[], start + Duration::from_secs(3));
        assert_eq!(info.first().map(|i| i.link_kind), Some(LinkKind::Bluetooth));
        assert_eq!(t.direct_link(&b), Some(LinkTarget::Ble(3)));
        assert!(!t.ble_wanted(&b[..8]));
        // The next one counts from its own start, however long ago the first was.
        assert_eq!(ip(&mut t, 300).close_ble, None);
        assert_eq!(t.ble_link(&b), Some(3));
    }

    #[test]
    fn bluetooth_takes_over_when_ip_goes_quiet() {
        let (a, b) = (pid('a'), pid('b'));
        let start = Instant::now() - Duration::from_secs(60);
        let mut t = RoutingTable::new(&a);
        t.set_ip_window(Duration::from_secs(10));
        direct(&mut t, &b, addr(2), start);
        // No IP traffic for 60 s: the stale address no longer blocks a Bluetooth link.
        assert!(t.ble_wanted(&b[..8]));
        let u = ble(&mut t, &b, 9, Instant::now());
        assert!(u.close_ble.is_none() && !u.is_new);
        assert_eq!(u.info.unwrap().link_kind, LinkKind::Bluetooth);
        assert_eq!(t.direct_link(&b), Some(LinkTarget::Ble(9)));
        // The link drops but the peer still has an address: prune decides later.
        let (_, info, lost) = t.drop_ble(9, Instant::now()).unwrap();
        assert!(lost.is_empty());
        assert_eq!(info.unwrap().link_kind, LinkKind::Ip);
    }

    #[test]
    fn goodbyes_count_only_on_the_peers_own_link_and_take_its_routes() {
        let (a, b, c) = (pid('a'), pid('b'), pid('c'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        direct(&mut t, &b, addr(2), now);
        t.apply_announce(&b, &[ap(&c, "C", 1)], None, now);
        // A goodbye from another address, or on a Bluetooth link B doesn't use, is ignored.
        assert!(t.drop_departed(&b, Some(SocketAddr::from(([10, 0, 0, 9], 2)).ip()), None, now).is_none());
        assert!(t.drop_departed(&b, None, Some(4), now).is_none());
        assert!(t.info(&b).is_some());
        // From B's own address: B goes, and C, reached through it, with it.
        let (ble, mut lost) = t.drop_departed(&b, Some(addr(2).ip()), None, now).unwrap();
        lost.sort();
        assert_eq!((ble, lost), (None, vec![b.clone(), c.clone()]));
        assert!(t.info(&b).is_none() && t.info(&c).is_none());
    }

    #[test]
    fn a_refused_neighbour_goes_unless_bluetooth_still_reaches_it() {
        let (a, b, c) = (pid('a'), pid('b'), pid('c'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        direct(&mut t, &b, addr(2), now);
        // C's IP went quiet, so a Bluetooth link took over its traffic.
        direct(&mut t, &c, addr(3), now - Duration::from_secs(60));
        ble(&mut t, &c, 7, now);
        assert!(t.ip_refused(addr(9), now).is_none());
        assert_eq!(t.ip_refused(addr(2), now).unwrap().1, vec![b.clone()]);
        // C keeps its Bluetooth link, which now carries its traffic.
        let (info, lost) = t.ip_refused(addr(3), now).unwrap();
        assert!(lost.is_empty());
        assert_eq!(info.unwrap().link_kind, LinkKind::Bluetooth);
        assert_eq!(t.direct_link(&c), Some(LinkTarget::Ble(7)));
    }

    #[test]
    fn signal_bars_take_the_weakest_part_of_the_route() {
        let tcp = Some((LinkTarget::Tcp(addr(1)), RSSI_UNKNOWN));
        let ble = |rssi| Some((LinkTarget::Ble(1), rssi));
        assert_eq!(signal_bars(None, 1, false, None), 0);
        assert_eq!(signal_bars(tcp, 1, false, Some(20.0)), 3);
        assert_eq!(signal_bars(ble(-60), 1, false, None), 3);
        assert_eq!(signal_bars(ble(RSSI_UNKNOWN), 1, false, None), 2);
        assert_eq!(signal_bars(ble(-80), 1, false, None), 2);
        assert_eq!(signal_bars(ble(-95), 1, false, None), 1);
        assert_eq!(signal_bars(Some((LinkTarget::Lora { radio: 1, node: 2 }, RSSI_UNKNOWN)), 1, true, None), 1);
        // Hops, a LoRa crossing and a slow round trip each cap the bars.
        assert_eq!(signal_bars(tcp, 2, false, None), 2);
        assert_eq!(signal_bars(tcp, 4, false, None), 1);
        assert_eq!(signal_bars(tcp, 2, true, None), 1);
        assert_eq!(signal_bars(tcp, 1, false, Some(600.0)), 2);
        assert_eq!(signal_bars(tcp, 1, false, Some(2000.0)), 1);
    }

    #[test]
    fn a_route_through_a_wifi_neighbour_beats_one_through_bluetooth() {
        let (a, b, c, d) = (pid('a'), pid('b'), pid('c'), pid('d'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        // B is on Bluetooth (its IP went quiet), C on Wi-Fi. Both reach D in one hop.
        direct(&mut t, &b, addr(2), now - Duration::from_secs(60));
        ble(&mut t, &b, 7, now);
        direct(&mut t, &c, addr(3), now);
        t.apply_announce(&b, &[ap(&d, "Delta", 1)], None, now);
        assert_eq!(t.next_hop(&d).unwrap().0, b);
        t.apply_announce(&c, &[ap(&d, "Delta", 1)], None, now);
        assert_eq!(t.next_hop(&d).unwrap().0, c, "same hops, but C is on Wi-Fi");
        // B's announce doesn't take it back.
        t.apply_announce(&b, &[ap(&d, "Delta", 1)], None, now);
        assert_eq!(t.next_hop(&d).unwrap().0, c);
        assert_eq!(t.info(&d).unwrap().signal_bars, 2);
    }

    #[test]
    fn failed_connections_and_left_networks_let_other_links_take_over() {
        let (a, b, c, d) = (pid('a'), pid('b'), pid('c'), pid('d'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        direct(&mut t, &b, addr(2), now);
        // C is also heard on LoRa.
        direct(&mut t, &c, addr(3), now);
        lora(&mut t, &c, 1, 0x33, now);
        assert_eq!(t.direct_link(&c), Some(LinkTarget::Tcp(addr(3))));
        // A failed connect to C: LoRa carries its traffic now.
        assert_eq!(t.ip_failed(addr(3), now).unwrap().link_kind, LinkKind::Lora);
        assert!(t.ip_failed(addr(3), now).is_none(), "only once");
        // B has nothing else, so it stays on IP, but a Bluetooth link may open to it now.
        assert!(!t.ble_wanted(&b[..8]));
        assert!(t.ip_failed(addr(2), now).is_none());
        assert!(t.ble_wanted(&b[..8]));
        assert_eq!(t.direct_link(&b), Some(LinkTarget::Tcp(addr(2))));
        // IP traffic counts again.
        t.touch_direct(&b, true, now);
        assert!(!t.ble_wanted(&b[..8]));

        // This device left 10.0.0.0/8 for 192.168.1.0/24: D (10.0.0.1) can't be reached there,
        // a same-host peer can.
        let mut t = RoutingTable::new(&a);
        direct(&mut t, &d, addr(4), now);
        lora(&mut t, &d, 1, 0x44, now);
        direct(&mut t, &b, SocketAddr::from(([127, 0, 0, 1], 5)), now);
        let on_lan = [(Ipv4Addr::new(10, 0, 0, 5), Ipv4Addr::new(255, 0, 0, 0))];
        assert!(t.ip_unroutable(&on_lan, now).is_empty());
        let moved = t.ip_unroutable(&[(Ipv4Addr::new(192, 168, 1, 5), Ipv4Addr::new(255, 255, 255, 0))], now);
        assert_eq!(moved.iter().map(|i| (i.peer_id.clone(), i.link_kind)).collect::<Vec<_>>(), vec![(d.clone(), LinkKind::Lora)]);
        assert!(!t.ble_wanted(&b[..8]));
    }

    #[test]
    fn diagnostics_describe_each_route() {
        let (a, b, c) = (pid('a'), pid('b'), pid('c'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        direct(&mut t, &b, addr(2), now);
        t.apply_announce(&b, &[ap(&c, "Charlie", 1)], None, now);
        let mut d = t.diagnostics(now);
        d.sort_by(|x, y| x.id.cmp(&y.id));
        assert_eq!(d[0].route, "Wi-Fi 10.0.0.1:2");
        assert_eq!((d[0].addr, d[0].bars, d[0].ip_heard), (Some(addr(2)), 3, Some(Duration::ZERO)));
        assert_eq!(d[1].route, format!("via {} (2 hops)", t.info(&b).unwrap().display_name));
        assert_eq!((d[1].addr, d[1].bars), (None, 2));
    }

    #[test]
    fn a_slow_beaconing_neighbour_keeps_its_ip_between_beacons() {
        let (a, b) = (pid('a'), pid('b'));
        let heard = Instant::now() - Duration::from_secs(28);
        let mut t = RoutingTable::new(&a);
        // We beacon every 5 s (window 10 s, prune 15 s); the peer is on Eco, every 30 s.
        t.set_ip_window(Duration::from_secs(10));
        let eco = PeerStatus { beacon_secs: 30, ..PeerStatus::default() };
        t.upsert_direct(&b, "N", &DeviceMeta::default(), &eco, addr(2), heard);
        // 28 s after its last beacon its IP still works, so no Bluetooth link is wanted...
        assert!(!t.ble_wanted(&b[..8]));
        assert_eq!(t.direct_link(&b), Some(LinkTarget::Tcp(addr(2))));
        // ...and it outlives our own 15 s timeout.
        assert!(t.prune(Instant::now(), Duration::from_secs(15)).is_empty());
        // A peer that beacons as often as we do goes quiet on our window.
        let c = pid('c');
        let fast = PeerStatus { beacon_secs: 5, ..PeerStatus::default() };
        t.upsert_direct(&c, "N", &DeviceMeta::default(), &fast, addr(3), heard);
        assert!(t.ble_wanted(&c[..8]));
        assert_eq!(t.prune(Instant::now(), Duration::from_secs(15)), vec![c]);
    }

    fn lora(t: &mut RoutingTable, id: &str, radio: u32, node: u32, now: Instant) -> DirectUpdate {
        let meta = DeviceMeta { app: "0.5.0".into(), ..DeviceMeta::default() };
        t.upsert_link(id, "N", &meta, &PeerStatus::default(), DirectLink::Lora { radio, node }, now)
    }

    fn direct_v(t: &mut RoutingTable, id: &str, a: SocketAddr, app: &str, now: Instant) {
        let meta = DeviceMeta { app: app.into(), ..DeviceMeta::default() };
        t.upsert_link(id, "N", &meta, &PeerStatus::default(), DirectLink::Ip(a), now);
    }

    #[test]
    fn slow_field_round_trips_and_stays_off_for_old_builds() {
        let c = pid('c');
        let wire = |p: &AnnouncedPeer| rmp_serde::to_vec(p).unwrap();
        let back = |b: &[u8]| rmp_serde::from_slice::<AnnouncedPeer>(b).unwrap();
        // Slow with no parent still lines up: parent goes out empty.
        let p = AnnouncedPeer { slow: true, ..ap(&c, "C", 2) };
        assert_eq!(back(&wire(&p)), p);
        let plain = ap(&c, "C", 1);
        let with_parent = AnnouncedPeer { parent: pid('d'), ..ap(&c, "C", 3) };
        // Not slow: exactly the 0.4.5 layout.
        #[derive(Serialize)]
        struct Old<'a>(&'a str, &'a str, u8, DeviceMeta, PeerStatus);
        assert_eq!(wire(&plain), rmp_serde::to_vec(&Old(&c, "C", 1, DeviceMeta::default(), PeerStatus::default())).unwrap());
        assert_eq!(back(&wire(&with_parent)), with_parent);

        // Only 0.5.0 and newer neighbours are told.
        let (a, b, n_old, n_new) = (pid('a'), pid('b'), pid('1'), pid('2'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        lora(&mut t, &b, 1, 0x20, now);
        direct_v(&mut t, &n_old, addr(3), "0.4.6", now);
        direct_v(&mut t, &n_new, addr(4), "0.5.0", now);
        let find = |v: Vec<AnnouncedPeer>| v.into_iter().find(|p| p.id == b).unwrap();
        assert!(!find(t.announce_for(&n_old)).slow);
        assert!(find(t.announce_for(&n_new)).slow);
        assert!(t.is_slow(&b) && !t.is_slow(&n_new));
        assert_eq!(t.info(&b).unwrap().link_kind, LinkKind::Lora);
    }

    #[test]
    fn segment_announce_leaves_out_the_segment() {
        let (a, x, y, w, z) = (pid('a'), pid('1'), pid('2'), pid('3'), pid('4'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        lora(&mut t, &x, 1, 0x10, now); // on the radio
        t.apply_announce(&x, &[ap(&y, "Y", 1)], None, now); // behind a node on the radio
        direct(&mut t, &w, addr(2), now); // our Wi-Fi neighbour
        t.apply_announce(&w, &[ap(&z, "A rather long device name", 1)], None, now);
        let seg = t.segment_announce(1);
        let ids: Vec<&str> = seg.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec![w.as_str(), z.as_str()]);
        let zp = &seg[1];
        assert_eq!((zp.name.chars().count(), zp.parent.as_str(), zp.meta.app.as_str()), (16, w.as_str(), ""));
        // Another radio hears everything.
        assert_eq!(t.segment_announce(2).len(), 4);
        // Y is learned over LoRa: slow, and kept for SLOW_PRUNE.
        assert!(t.is_slow(&y));
        let later = now + Duration::from_secs(120);
        let lost = t.prune(later, Duration::from_secs(15));
        assert!(lost.contains(&w) && lost.contains(&z));
        assert!(t.contains(&x) && t.contains(&y));
        let lost = t.prune(now + SLOW_PRUNE + Duration::from_secs(1), Duration::from_secs(15));
        assert!(lost.contains(&x) && lost.contains(&y));
    }

    #[test]
    fn fast_routes_beat_lora_and_lora_catches_lost_routes() {
        let (a, b, c) = (pid('a'), pid('b'), pid('c'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        // C is heard on LoRa, then a Wi-Fi neighbour offers a route: the route wins.
        assert!(lora(&mut t, &c, 1, 0x30, now).is_new);
        direct(&mut t, &b, addr(2), now);
        let changed = t.apply_announce(&b, &[ap(&c, "C", 1)], None, now);
        assert_eq!(changed.iter().find(|p| p.peer_id == c).map(|p| (p.hop_count, p.slow_route)), Some((2, false)));
        assert_eq!(t.next_hop(&c).unwrap().0, b);
        // Hearing it on LoRa again doesn't take the route away.
        let u = lora(&mut t, &c, 1, 0x30, now);
        assert!(u.info.is_none() && !u.is_new);
        assert_eq!(t.next_hop(&c).unwrap().0, b);
        // A slow route doesn't replace a fast one with more hops.
        let d = pid('d');
        direct(&mut t, &d, addr(4), now);
        t.apply_announce(&d, &[AnnouncedPeer { slow: true, ..ap(&c, "C", 0) }], None, now);
        assert_eq!(t.next_hop(&c).unwrap().0, b);
        // B's link goes: C falls back to LoRa instead of being lost.
        let lost = t.prune(now + Duration::from_secs(20), Duration::from_secs(15));
        assert!(lost.contains(&b) && !lost.contains(&c));
        let changed = t.take_changed();
        assert!(changed.iter().any(|p| p.peer_id == c && p.link_kind == LinkKind::Lora));
        assert_eq!(t.direct_link(&c), Some(LinkTarget::Lora { radio: 1, node: 0x30 }));
        // The radio goes: C goes with it.
        let (_, lost) = t.drop_lora(1, now);
        assert_eq!(lost, vec![c.clone()]);
    }

    #[test]
    fn a_lora_node_number_names_one_device() {
        let (a, b, c) = (pid('a'), pid('b'), pid('c'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        lora(&mut t, &b, 1, 0x40, now);
        assert_eq!(t.lora_peer(1, 0x40), Some(b.clone()));
        // The radio now serves another phone.
        let u = lora(&mut t, &c, 1, 0x40, now);
        assert_eq!(u.lost, vec![b.clone()]);
        assert_eq!(t.lora_peer(1, 0x40), Some(c.clone()));
        assert_eq!(t.lora_count(1), 1);
    }

    #[test]
    fn relayed_peer_becomes_a_bluetooth_neighbour() {
        let (a, b, c) = (pid('a'), pid('b'), pid('c'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        direct(&mut t, &b, addr(2), now);
        t.apply_announce(&b, &[ap(&c, "C", 1)], None, now);
        let u = ble(&mut t, &c, 1, now);
        assert!(u.is_new);
        let info = u.info.unwrap();
        assert_eq!((info.hop_count, info.link_kind, info.route_parent.as_str()), (1, LinkKind::Bluetooth, ""));
        assert_eq!(t.next_hop(&c), Some((c.clone(), LinkTarget::Ble(1))));
    }

    #[test]
    fn meta_and_status_propagate_through_announces() {
        let (a, b, c) = (pid('a'), pid('b'), pid('c'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        let meta = DeviceMeta { brand: "realme".into(), model: "RMX5061".into(), os: "Android 16".into(), app: "1.0".into() };
        let st = PeerStatus {
            battery: 42,
            charging: true,
            beacon_secs: 5,
            net: "Local LAN".into(),
            direct: 1,
            reach: 2,
            sound: 2,
            volume: 60,
            avatar: 0,
        };
        t.upsert_direct(&b, "B", &meta, &st, addr(2), now);
        let i = t.info(&b).unwrap();
        assert_eq!((i.device_brand.as_str(), i.os_version.as_str(), i.battery_percent, i.battery_charging), ("realme", "Android 16", 42, true));
        assert_eq!((i.sound_mode, i.volume_percent), (SoundMode::Vibrate, 60));
        // unchanged hello/beacon → no event
        assert!(t.upsert_direct(&b, "B", &meta, &st, addr(2), now).0.is_none());
        // battery change → event
        let st2 = PeerStatus { battery: 41, ..st.clone() };
        assert_eq!(t.upsert_direct(&b, "B", &meta, &st2, addr(2), now).0.unwrap().battery_percent, 41);
        // B's own status arrives with its announce; C's meta travels in the list
        let st3 = PeerStatus { battery: 40, ..st.clone() };
        let mut c_ap = ap(&c, "C", 1);
        c_ap.meta.brand = "Apple".into();
        c_ap.status.battery = 77;
        let changed = t.apply_announce(&b, &[c_ap], Some(&st3), now);
        assert_eq!(changed.len(), 2);
        assert_eq!(t.info(&b).unwrap().battery_percent, 40);
        let ci = t.info(&c).unwrap();
        assert_eq!((ci.device_brand.as_str(), ci.battery_percent, ci.rssi_dbm), ("Apple", 77, RSSI_UNKNOWN));
        // relayed info is re-announced onwards
        let fwd = t.announce_for(&pid('z'));
        assert!(fwd.iter().any(|p| p.id == c && p.meta.brand == "Apple" && p.status.battery == 77));
        // out-of-range battery is sanitised
        let bad = PeerStatus { battery: 180, charging: true, sound: 9, volume: 140, ..PeerStatus::default() };
        let i = t.upsert_direct(&b, "B", &meta, &bad, addr(2), now).0.unwrap();
        assert_eq!((i.battery_percent, i.battery_charging), (255, false));
        assert_eq!((i.sound_mode, i.volume_percent), (SoundMode::Unknown, 255));
    }

    #[test]
    fn rssi_resolution_throttle_and_staleness() {
        let (a, b) = (pid('a'), "0123abcd".repeat(4));
        let other = format!("0123abce{}", "0".repeat(24));
        let t0 = Instant::now();
        let mut t = RoutingTable::new(&a);
        direct(&mut t, &b, addr(2), t0);
        direct(&mut t, &other, addr(3), t0);
        assert_eq!(t.info(&b).unwrap().rssi_dbm, RSSI_UNKNOWN);
        assert!(t.info(&b).unwrap().estimated_meters < 0.0);
        // unknown / ambiguous / too short refs resolve to nothing
        assert!(t.update_rssi("ffffffff", -60, t0).is_none());
        assert!(t.update_rssi("0123abc", -60, t0).is_none());
        assert!(t.update_rssi("0123ab", -60, t0).is_none());
        // prefix and ip:port both resolve; first reading is always emitted
        let i = t.update_rssi("0123ABCD", -60, t0).unwrap();
        assert_eq!(i.rssi_dbm, -60);
        assert!(i.estimated_meters > 0.5 && i.estimated_meters < 2.0);
        // within 2 s → throttled even if it moved
        assert!(t.update_rssi("10.0.0.1:2", -80, t0 + Duration::from_millis(500)).is_none());
        // smoothed value was still updated and shows in info()
        assert!(t.info(&b).unwrap().rssi_dbm < -60);
        // after 2 s a meaningful change is emitted
        assert!(t.update_rssi(&b, -80, t0 + Duration::from_secs(3)).is_some());
        // tiny change is not
        let cur = t.info(&b).unwrap().rssi_dbm;
        assert!(t.update_rssi(&b, cur, t0 + Duration::from_secs(6)).is_none());
        // upserts keep the reading
        direct(&mut t, &b, addr(2), t0 + Duration::from_secs(6));
        assert_eq!(t.info(&b).unwrap().rssi_dbm, cur);
        // a stale reading becomes unknown and the next upsert reports it
        let later = t0 + Duration::from_secs(6) + RSSI_STALE + Duration::from_secs(1);
        let i = t.upsert_direct(&b, "N", &DeviceMeta::default(), &PeerStatus::default(), addr(2), later);
        assert_eq!(i.0.unwrap().rssi_dbm, RSSI_UNKNOWN);
    }

    /// A direct neighbour over Wi-Fi that beats every 5 s.
    fn beating(t: &mut RoutingTable, id: &str, port: u16, now: Instant) {
        let st = PeerStatus { beacon_secs: 5, ..Default::default() };
        t.upsert_direct(id, "N", &DeviceMeta::default(), &st, addr(port), now);
    }

    /// `n` device ids.
    fn crowd(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("{:032x}", 0xabc0_0000_u64 + i as u64 * 7919)).collect()
    }

    /// Device `me` in a room where everyone reaches everyone.
    fn in_room(ids: &[String], me: usize, now: Instant) -> RoutingTable {
        let mut t = RoutingTable::new(&ids[me]);
        let others = || ids.iter().enumerate().filter(|(i, _)| *i != me);
        for (i, id) in others() {
            beating(&mut t, id, 1000 + i as u16, now);
        }
        for (_, id) in others() {
            let list: Vec<AnnouncedPeer> = others().filter(|(_, o)| *o != id).map(|(_, o)| ap(o, "P", 1)).collect();
            t.apply_announce(id, &list, None, now);
        }
        t
    }

    #[test]
    fn exactly_two_devices_back_up_each_neighbour() {
        let now = Instant::now();
        let ids = crowd(12);
        let tables: Vec<RoutingTable> = (0..ids.len()).map(|i| in_room(&ids, i, now)).collect();
        for msg in [[1u8; 16], [2; 16], [77; 16]] {
            for to in 1..ids.len() {
                let senders = (1..ids.len()).filter(|&r| r != to && !tables[r].flood_covered(&msg, &ids[0], &ids[to], now)).count();
                assert_eq!(senders, BACKUPS, "device {to}");
            }
        }
        // With nobody else to back it up, everyone still sends.
        let three = in_room(&ids[..3], 1, now);
        assert!(!three.flood_covered(&[1; 16], &ids[0], &ids[2], now));
    }

    #[test]
    fn a_flood_is_skipped_only_when_both_ends_confirm() {
        let now = Instant::now();
        let ids = crowd(12);
        let msg = [5u8; 16];
        // A relay that isn't one of the two backups for device 1.
        let me = (2..ids.len()).find(|&r| in_room(&ids, r, now).flood_covered(&msg, &ids[0], &ids[1], now)).unwrap();
        let room = || in_room(&ids, me, now);
        let without = |who: usize, out: usize| -> Vec<AnnouncedPeer> {
            (0..ids.len()).filter(|i| ![who, out, me].contains(i)).map(|i| ap(&ids[i], "P", 1)).collect()
        };
        // The target doesn't list the sender: the sender's word alone isn't enough.
        let mut t = room();
        t.apply_announce(&ids[1], &without(1, 0), None, now);
        assert!(!t.flood_covered(&msg, &ids[0], &ids[1], now) && !t.sends_itself(&ids[0], &ids[1], now));
        // Nor is the target's.
        let mut t = room();
        t.apply_announce(&ids[0], &without(0, 1), None, now);
        assert!(!t.flood_covered(&msg, &ids[0], &ids[1], now) && !t.sends_itself(&ids[0], &ids[1], now));
        // Two hops apart, or over LoRa: not direct.
        for p in [ap(&ids[1], "P", 2), AnnouncedPeer { slow: true, ..ap(&ids[1], "P", 1) }] {
            let mut t = room();
            let mut list = without(0, 1);
            list.push(p);
            t.apply_announce(&ids[0], &list, None, now);
            assert!(!t.flood_covered(&msg, &ids[0], &ids[1], now) && !t.sends_itself(&ids[0], &ids[1], now));
        }
        // Lists older than two beats don't count; an unknown sender never does.
        let t = room();
        assert!(t.flood_covered(&msg, &ids[0], &ids[1], now + Duration::from_secs(10)));
        assert!(!t.flood_covered(&msg, &ids[0], &ids[1], now + Duration::from_secs(12)));
        assert!(!t.flood_covered(&msg, &pid('f'), &ids[1], now));
        // A better copy of something everyone had needs no backups: in a room nobody sends it again.
        for r in 2..ids.len() {
            assert!(in_room(&ids, r, now).sends_itself(&ids[0], &ids[1], now), "device {r}");
        }
    }

    #[test]
    fn routing_updates_carry_only_changes() {
        let (a, b, c, d) = (pid('a'), pid('b'), pid('c'), pid('d'));
        let now = Instant::now();
        let link = LinkTarget::Tcp(addr(2));
        let mut from = RoutingTable::new(&b);
        let mut to = RoutingTable::new(&a);
        beating(&mut from, &a, 1, now);
        beating(&mut from, &c, 3, now);
        beating(&mut to, &b, 2, now);

        let u = from.routes_for(&a, link, now);
        assert!(u.reset && u.changed.len() == 1);
        assert!(to.apply_routes(&b, &u, None, now).is_some());
        assert_eq!(to.hops_of(&c), Some(2));
        // Nothing new: an empty update, which still keeps the route alive.
        let later = now + Duration::from_secs(14);
        let u = from.routes_for(&a, link, later);
        assert_eq!((u.reset, u.changed.len(), u.gone.len()), (false, 0, 0));
        to.touch_direct(&b, true, later);
        to.apply_routes(&b, &u, None, later).unwrap();
        to.prune(now + Duration::from_secs(20), Duration::from_secs(15));
        assert_eq!(to.hops_of(&c), Some(2));

        // A lost update is noticed at the next one; the whole list then repairs it.
        beating(&mut from, &d, 4, later);
        let lost = from.routes_for(&a, link, later);
        assert_eq!(lost.changed.len(), 1);
        let next = from.routes_for(&a, link, later);
        assert!(next.changed.is_empty());
        assert!(to.apply_routes(&b, &next, None, later).is_none(), "asks");
        assert_eq!(to.hops_of(&d), None);
        assert!(from.forget_sent(&a, later));
        let full = from.routes_for(&a, link, later);
        assert!(full.reset && full.changed.len() == 2);
        assert!(!from.forget_sent(&a, later), "not twice in a second");
        to.apply_routes(&b, &full, None, later).unwrap();
        assert_eq!(to.hops_of(&d), Some(2));

        // One that left is named, and stops being refreshed.
        from.peers.remove(&d);
        from.sent.get_mut(&a).unwrap().updates = 0;
        let u = from.routes_for(&a, link, later);
        assert_eq!((u.reset, &u.gone), (false, &vec![d.clone()]));
        to.apply_routes(&b, &u, None, later).unwrap();
        assert!(!to.heard[&b].peers.contains_key(&d));
        // A new link, or twelve updates, start over.
        assert!(from.routes_for(&a, LinkTarget::Ble(1), later).reset);
        let resets = (0..24).filter(|_| from.routes_for(&a, LinkTarget::Ble(1), later).reset).count();
        assert_eq!(resets, 2);
        // Lists go with their neighbour.
        to.peers.remove(&b);
        to.prune(later, Duration::from_secs(15));
        assert!(to.heard.is_empty());
    }

    #[test]
    fn a_neighbour_cannot_make_its_list_grow() {
        let (a, b) = (pid('a'), pid('b'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        beating(&mut t, &b, 2, now);
        for (i, ids) in crowd(300).chunks(50).enumerate() {
            let changed = ids.iter().map(|id| ap(id, &"x".repeat(5000), 1)).collect();
            let u = RoutesUpdate { seq: i as u32, reset: i == 0, changed, gone: Vec::new() };
            t.apply_routes(&b, &u, None, now).unwrap();
        }
        let kept = &t.heard[&b].peers;
        assert_eq!(kept.len(), MAX_ANNOUNCED);
        assert!(kept.values().all(|p| p.name.len() <= MAX_NAME_CHARS * 4));
    }

    #[test]
    fn rtt_and_counts() {
        let (a, b, c) = (pid('a'), pid('b'), pid('c'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        direct(&mut t, &b, addr(2), now);
        t.apply_announce(&b, &[ap(&c, "C", 1)], None, now);
        assert_eq!(t.counts(), (1, 2));
        assert!(t.rtt_ms(&b).is_none());
        t.record_rtt(&b, 20.0);
        t.record_rtt(&b, 40.0);
        let r = t.rtt_ms(&b).unwrap();
        assert!(r > 20.0 && r < 40.0);
    }

    #[test]
    fn old_frames_decode_with_defaults() {
        #[derive(Serialize)]
        struct OldHello {
            peer_id: String,
            name: String,
            port: u16,
        }
        let bytes = rmp_serde::to_vec(&OldHello { peer_id: pid('a'), name: "A".into(), port: 9 }).unwrap();
        let h: Hello = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!((h.status.battery, h.meta.brand.as_str()), (255, ""));
        #[derive(Serialize)]
        struct OldAp {
            id: String,
            name: String,
            hops: u8,
        }
        let bytes = rmp_serde::to_vec(&vec![OldAp { id: pid('c'), name: "C".into(), hops: 1 }]).unwrap();
        let l: Vec<AnnouncedPeer> = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!(l[0].status.battery, 255);
    }

    #[test]
    fn route_parent_version_gate() {
        for v in ["0.4.5", "0.4.10", "0.5", "1.0.0", "v0.4.5", "0.4.5-debug"] {
            assert!(supports_route_parent(v), "{v}");
        }
        for v in ["", "0.4.4", "0.3.9", "dev"] {
            assert!(!supports_route_parent(v), "{v}");
        }
    }

    fn with_app(t: &mut RoutingTable, id: &str, app: &str, a: SocketAddr, now: Instant) {
        let meta = DeviceMeta { app: app.into(), ..Default::default() };
        t.upsert_direct(id, "N", &meta, &PeerStatus::default(), a, now);
    }

    #[test]
    fn route_parents_rebuild_the_path() {
        // A — B — C — D — E in a line, seen from A.
        let (a, b, c, d, e) = (pid('a'), pid('b'), pid('c'), pid('d'), pid('e'));
        let now = Instant::now();
        // C's view: D direct, E behind D.
        let mut tc = RoutingTable::new(&c);
        with_app(&mut tc, &b, "0.4.5", addr(2), now);
        with_app(&mut tc, &d, "0.4.5", addr(4), now);
        tc.apply_announce(&d, &[ap(&e, "E", 1)], None, now);
        // B's view, from C's announce.
        let mut tb = RoutingTable::new(&b);
        with_app(&mut tb, &a, "0.4.5", addr(1), now);
        with_app(&mut tb, &c, "0.4.5", addr(3), now);
        tb.apply_announce(&c, &tc.announce_for(&b), None, now);
        assert_eq!(tb.info(&e).unwrap().route_parent, d);
        // A's view, from B's announce.
        let mut ta = RoutingTable::new(&a);
        with_app(&mut ta, &b, "0.4.5", addr(2), now);
        ta.apply_announce(&b, &tb.announce_for(&a), None, now);
        let parent = |id: &str| ta.info(id).unwrap().route_parent;
        assert_eq!(parent(&b), "");
        assert_eq!(parent(&c), b);
        assert_eq!(parent(&d), c);
        assert_eq!(parent(&e), d);
        assert_eq!(ta.info(&e).unwrap().hop_count, 4);
    }

    #[test]
    fn route_parent_falls_back_to_next_hop() {
        let (a, b, c, d, x) = (pid('a'), pid('b'), pid('c'), pid('d'), pid('9'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        with_app(&mut t, &b, "0.4.4", addr(2), now);
        // An old announcer names no parent; a bogus one names a peer we don't know.
        let mut far = ap(&d, "D", 2);
        far.parent = x.clone();
        t.apply_announce(&b, &[ap(&c, "C", 2), far], None, now);
        assert_eq!(t.info(&c).unwrap().route_parent, b);
        assert_eq!(t.info(&d).unwrap().route_parent, b);
    }

    #[test]
    fn old_neighbours_get_the_old_announce_layout() {
        #[derive(Deserialize)]
        #[allow(dead_code)]
        struct OldAp {
            id: String,
            name: String,
            hops: u8,
            meta: DeviceMeta,
            status: PeerStatus,
        }
        let (a, b, c, d, e) = (pid('a'), pid('b'), pid('c'), pid('d'), pid('e'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        with_app(&mut t, &b, "0.4.4", addr(2), now);
        with_app(&mut t, &c, "0.4.5", addr(3), now);
        with_app(&mut t, &d, "0.4.5", addr(4), now);
        t.apply_announce(&d, &[ap(&e, "E", 1)], None, now);
        // 0.4.4 decodes what we send it; 0.4.5 also gets E's parent.
        let old = rmp_serde::to_vec(&t.announce_for(&b)).unwrap();
        let decoded: Vec<OldAp> = rmp_serde::from_slice(&old).expect("0.4.4 layout");
        assert!(decoded.iter().any(|p| p.id == e));
        let new: Vec<AnnouncedPeer> = rmp_serde::from_slice(&rmp_serde::to_vec(&t.announce_for(&c)).unwrap()).unwrap();
        assert_eq!(new.iter().find(|p| p.id == e).unwrap().parent, d);
        assert!(new.iter().filter(|p| p.hops == 1).all(|p| p.parent.is_empty()));
    }

    #[test]
    fn the_repeat_memory_stays_the_same_size() {
        let id = |n: u32| {
            let mut b = [0u8; 16];
            b[..4].copy_from_slice(&n.to_be_bytes());
            b
        };
        let mut s = SeenCache::default();
        for n in 0..10_000 {
            assert!(s.insert(id(n)), "a new message");
            assert!(!s.insert(id(n)), "its repeat");
        }
        assert_eq!((s.0.len(), s.0.cap().get()), (SEEN_CAPACITY, SEEN_CAPACITY));
    }

    #[test]
    fn seen_cache_dedupes() {
        let mut s = SeenCache::default();
        assert!(s.insert([1; 16]));
        assert!(!s.insert([1; 16]));
        assert!(s.insert([2; 16]));
    }

    #[test]
    fn a_copy_with_more_hops_left_is_not_a_repeat() {
        let mut s = SeenCache::default();
        let visits: Vec<Visit> = [2, 2, 1, 4, 3, 5, 5].iter().map(|&ttl| s.visit([1; 16], ttl)).collect();
        use Visit::*;
        assert_eq!(visits, [New, Repeat, Repeat, Further, Repeat, Further, Repeat]);
        // Our own messages and refused ones stay repeats, however far a copy could go.
        assert!(s.insert([2; 16]) && !s.insert([1; 16]));
        assert_eq!((s.visit([1; 16], 5), s.visit([2; 16], 5)), (Repeat, Repeat));
    }

    #[test]
    fn distance_vector_and_next_hop() {
        let (a, b, c, d) = (pid('a'), pid('b'), pid('c'), pid('d'));
        let now = Instant::now();
        // A's table: B is a direct neighbour; B announces C (direct to B) and D (2 hops from B).
        let mut t = RoutingTable::new(&a);
        assert!(t.upsert_direct(&b, "Bravo", &DeviceMeta::default(), &PeerStatus::default(), addr(2), now).1);
        let changed = t.apply_announce(
            &b,
            &[
                ap(&c, "Charlie", 1),
                ap(&d, "Delta", 2),
                ap(&a, "self", 1),
            ],
            None,
            now,
        );
        assert_eq!(changed.len(), 2);
        assert_eq!(t.info(&c).unwrap().hop_count, 2);
        assert_eq!(t.info(&d).unwrap().hop_count, 3);
        assert_eq!(t.next_hop(&c), Some((b.clone(), LinkTarget::Tcp(addr(2)))));
        assert!(t.direct_addr(&c).is_none());

        // split horizon: routes learned via B are not announced back to B
        let to_b = t.announce_for(&b);
        assert!(to_b.is_empty());

        // C becomes directly reachable → direct wins
        direct(&mut t, &c, addr(3), now);
        assert_eq!(t.info(&c).unwrap().hop_count, 1);
        assert_eq!(t.next_hop(&c), Some((c.clone(), LinkTarget::Tcp(addr(3)))));
    }

    #[test]
    fn ttl_limits_announced_hops() {
        let (a, b, far) = (pid('a'), pid('b'), pid('f'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        direct(&mut t, &b, addr(2), now);
        t.apply_announce(&b, &[ap(&far, "F", MAX_HOPS)], None, now);
        assert!(!t.contains(&far));
    }

    #[test]
    fn prune_removes_routes_through_lost_neighbor() {
        let (a, b, c) = (pid('a'), pid('b'), pid('c'));
        let t0 = Instant::now();
        let mut t = RoutingTable::new(&a);
        direct(&mut t, &b, addr(2), t0);
        t.apply_announce(&b, &[ap(&c, "C", 1)], None, t0);
        let lost = t.prune(t0 + Duration::from_secs(20), Duration::from_secs(15));
        assert_eq!(lost.len(), 2);
        assert!(t.list().is_empty());
    }

    #[test]
    fn wire_roundtrip_is_compact_msgpack() {
        let env = Envelope {
            id: vec![9; 16],
            src: pid('a'),
            dst: None,
            ttl: DEFAULT_TTL,
            hops: 0,
            body: Body::Secure { data: vec![1, 2, 3] },
        };
        let bytes = rmp_serde::to_vec(&Wire::Env(env)).unwrap();
        assert!(bytes.len() < 100, "{} bytes", bytes.len());
        let Wire::Env(back) = rmp_serde::from_slice::<Wire>(&bytes).unwrap() else { panic!() };
        assert_eq!(back.id, vec![9; 16]);
    }

    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct OldStatus {
        battery: u8,
        charging: bool,
        beacon_secs: u32,
        net: String,
        direct: u16,
        reach: u16,
        sound: u8,
        volume: u8,
    }

    #[test]
    fn avatar_stays_off_the_wire_unless_set_and_off_for_older_neighbours() {
        let st = PeerStatus { battery: 50, net: "Local LAN".into(), sound: 1, volume: 70, ..PeerStatus::default() };
        let old = OldStatus { battery: 50, charging: false, beacon_secs: st.beacon_secs, net: "Local LAN".into(), direct: 0, reach: 0, sound: 1, volume: 70 };
        // Without an icon: byte for byte the 0.7 layout, both ways.
        let bytes = rmp_serde::to_vec(&st).unwrap();
        assert_eq!(bytes, rmp_serde::to_vec(&old).unwrap());
        assert_eq!(rmp_serde::from_slice::<OldStatus>(&bytes).unwrap(), old);
        assert_eq!(rmp_serde::from_slice::<PeerStatus>(&rmp_serde::to_vec(&old).unwrap()).unwrap(), st);
        // With one: it round-trips, and is cleaned on the way in.
        let with = PeerStatus { avatar: 1 + 2 * 16 + 9, ..st.clone() };
        assert_eq!(rmp_serde::from_slice::<PeerStatus>(&rmp_serde::to_vec(&with).unwrap()).unwrap(), with);
        assert_eq!(PeerStatus { avatar: 11, ..st.clone() }.sanitized().avatar, 0, "colour 10 doesn't exist");
        assert_eq!((clean_avatar(1), clean_avatar(250), clean_avatar(251), clean_avatar(0)), (1, 250, 0, 0));

        // A peer's icon is passed on to 0.8.0 neighbours only.
        let (a, b, n_old, n_new) = (pid('a'), pid('b'), pid('1'), pid('2'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        let meta = DeviceMeta { app: "0.8.0".into(), ..DeviceMeta::default() };
        t.upsert_link(&b, "B", &meta, &with, DirectLink::Ip(addr(2)), now);
        direct_v(&mut t, &n_old, addr(3), "0.7.2", now);
        direct_v(&mut t, &n_new, addr(4), "0.8.0", now);
        let icon_of = |v: Vec<AnnouncedPeer>| v.into_iter().find(|p| p.id == b).unwrap().status.avatar;
        assert_eq!(icon_of(t.announce_for(&n_new)), with.avatar);
        assert_eq!(icon_of(t.announce_for(&n_old)), 0);
        // A later status without one (a beacon) keeps the icon known.
        t.upsert_link(&b, "B", &meta, &st, DirectLink::Ip(addr(2)), now);
        assert_eq!(t.info(&b).unwrap().avatar, with.avatar);
    }

    #[test]
    fn group_voice_parts_stay_unreadable_to_older_members_and_text_stays_readable() {
        #[derive(Deserialize)]
        #[allow(dead_code)]
        struct OldGroupMsg {
            message_id: String,
            sender_name: String,
            text: String,
            ts: u64,
            #[serde(with = "serde_bytes")]
            ed_pub: Vec<u8>,
            #[serde(with = "serde_bytes")]
            sig: Vec<u8>,
        }
        let text = GroupMsg {
            message_id: "m".into(),
            sender_name: "A".into(),
            text: "hi".into(),
            ts: 7,
            ed_pub: vec![1; 32],
            sig: vec![2; 64],
            clip: None,
        };
        let bytes = rmp_serde::to_vec(&text).unwrap();
        assert_eq!(rmp_serde::from_slice::<OldGroupMsg>(&bytes).unwrap().text, "hi");
        assert_eq!(rmp_serde::from_slice::<GroupMsg>(&bytes).unwrap(), text);
        let clip = ClipPart {
            message_id: "m".into(),
            part: 0,
            parts: 1,
            ts: 7,
            sender_name: "A".into(),
            duration_ms: 1000,
            waveform: vec![3; 40],
            data: vec![4; 100],
        };
        let voice = GroupMsg { clip: Some(clip), ..text };
        let bytes = rmp_serde::to_vec(&voice).unwrap();
        assert!(rmp_serde::from_slice::<OldGroupMsg>(&bytes).is_err(), "0.7 drops it");
        assert_eq!(rmp_serde::from_slice::<GroupMsg>(&bytes).unwrap(), voice);
    }
}
