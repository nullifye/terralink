//! Multi-hop mesh: wire format, distance-vector routing table and duplicate cache.

use crate::{
    discovery::now_epoch,
    telemetry::{distance_bucket, rssi_to_meters, smooth_rssi, smooth_rtt, RSSI_UNKNOWN},
    PeerInfo, SoundMode,
};
use lru::LruCache;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::SocketAddr,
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

/// One frame on a TCP link.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum Wire {
    /// First frame on every outbound connection: identifies the sender & its listen port.
    Hello(Hello),
    Env(Envelope),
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
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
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
        }
    }
}

impl PeerStatus {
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

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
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
    /// when empty, and never sent to builds older than `ROUTE_PARENT_SINCE`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub parent: String,
}

/// True when a peer running app version `app` ("0.4.5", "1.2") understands
/// `AnnouncedPeer::parent`. Empty or unparsable versions count as old.
pub fn supports_route_parent(app: &str) -> bool {
    let mut parts = app.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty());
    let mut next = || parts.next().and_then(|n| n.parse::<u32>().ok());
    match next() {
        Some(major) => (major, next().unwrap_or(0), next().unwrap_or(0)) >= ROUTE_PARENT_SINCE,
        None => false,
    }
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

pub struct SeenCache(LruCache<[u8; 16], ()>);

impl Default for SeenCache {
    fn default() -> Self {
        Self(LruCache::new(NonZeroUsize::new(SEEN_CAPACITY).expect("non-zero")))
    }
}

impl SeenCache {
    /// Returns true when `id` had not been seen before.
    pub fn insert(&mut self, id: [u8; 16]) -> bool {
        self.0.put(id, ()).is_none()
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

    /// RSSI as it should be shown now: unknown for relayed peers or stale readings.
    fn effective_rssi(&self, now: Instant) -> i16 {
        match self.rssi_at {
            Some(at) if self.via.is_none() && now.saturating_duration_since(at) <= RSSI_STALE => self.rssi,
            _ => RSSI_UNKNOWN,
        }
    }
}

pub struct RoutingTable {
    local_id: String,
    peers: HashMap<String, PeerEntry>,
}

impl RoutingTable {
    pub fn new(local_id: &str) -> Self {
        Self {
            local_id: local_id.to_string(),
            peers: HashMap::new(),
        }
    }

    pub fn info(&self, id: &str) -> Option<PeerInfo> {
        self.info_at(id, Instant::now())
    }

    fn info_at(&self, id: &str, now: Instant) -> Option<PeerInfo> {
        let e = self.peers.get(id)?;
        let (ip, port) = match (&e.via, e.addr) {
            (None, Some(a)) => (a.ip().to_string(), a.port()),
            _ => (String::new(), 0),
        };
        let rssi = e.effective_rssi(now);
        Some(PeerInfo {
            peer_id: id.to_string(),
            display_name: e.name.clone(),
            ip_address: ip,
            port,
            hop_count: e.hops,
            route_parent: self.route_parent(e),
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
        })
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

    pub fn direct_addr(&self, id: &str) -> Option<SocketAddr> {
        self.peers.get(id).filter(|e| e.via.is_none()).and_then(|e| e.addr)
    }

    /// Records a directly reachable neighbour. Returns (changed info, newly direct).
    pub fn upsert_direct(
        &mut self,
        id: &str,
        name: &str,
        meta: &DeviceMeta,
        status: &PeerStatus,
        addr: SocketAddr,
        now: Instant,
    ) -> (Option<PeerInfo>, bool) {
        if id == self.local_id {
            return (None, false);
        }
        let name = clean_name(name);
        let meta = meta.sanitized();
        let status = status.sanitized();
        let epoch = now_epoch();
        let (changed, is_new) = match self.peers.get_mut(id) {
            Some(e) if e.via.is_none() => {
                let mut changed = false;
                if e.meta != meta {
                    e.meta = meta;
                    changed = true;
                }
                if e.status != status {
                    e.status = status;
                    changed = true;
                }
                // A BLE reading went stale since the UI last saw it → report "unknown".
                if e.effective_rssi(now) != e.rssi_emitted {
                    changed = true;
                }
                let new_loop = addr.ip().is_loopback();
                let old_loop = e.addr.map(|a| a.ip().is_loopback()).unwrap_or(true);
                // Prefer routable addresses over loopback for same-host peers.
                if e.addr != Some(addr) && (!new_loop || old_loop) {
                    e.addr = Some(addr);
                    changed = true;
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
                e.addr = Some(addr);
                e.via = None;
                e.parent = None;
                e.hops = 1;
                e.name = name;
                e.meta = meta;
                e.status = status;
                e.last_seen = now;
                e.last_seen_epoch = epoch;
                (true, true)
            }
            None => {
                let mut e = PeerEntry::new(name, Some(addr), None, 1, now, epoch);
                e.meta = meta;
                e.status = status;
                self.peers.insert(id.to_string(), e);
                (true, true)
            }
        };
        (if changed { self.emit(id, now) } else { None }, is_new)
    }

    pub fn touch_direct(&mut self, id: &str, now: Instant) {
        if let Some(e) = self.peers.get_mut(id) {
            if e.via.is_none() {
                e.last_seen = now;
                e.last_seen_epoch = now_epoch();
            }
        }
    }

    /// Applies a neighbour's distance-vector announcement. Returns changed peers.
    pub fn apply_announce(
        &mut self,
        via: &str,
        list: &[AnnouncedPeer],
        via_status: Option<&PeerStatus>,
        now: Instant,
    ) -> Vec<PeerInfo> {
        if self.direct_addr(via).is_none() {
            return Vec::new();
        }
        self.touch_direct(via, now);
        let epoch = now_epoch();
        let mut changed_ids = Vec::new();
        if let (Some(st), Some(e)) = (via_status, self.peers.get_mut(via)) {
            let st = st.sanitized();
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
            match self.peers.get_mut(&p.id) {
                Some(e) if e.via.is_none() => {}
                Some(e) => {
                    if e.via.as_deref() == Some(via) || hops < e.hops {
                        let changed = e.hops != hops
                            || e.via.as_deref() != Some(via)
                            || e.parent != parent
                            || e.name != name
                            || e.meta != meta
                            || e.status != status;
                        e.via = Some(via.to_string());
                        e.parent = parent;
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
                None => {
                    let mut e = PeerEntry::new(name, None, Some(via.to_string()), hops, now, epoch);
                    e.parent = parent;
                    e.meta = meta;
                    e.status = status;
                    self.peers.insert(p.id.clone(), e);
                    changed_ids.push(p.id.clone());
                }
            }
        }
        changed_ids.iter().filter_map(|id| self.emit(id, now)).collect()
    }

    /// Removes expired entries (and routes through expired neighbours).
    pub fn prune(&mut self, now: Instant, timeout: Duration) -> Vec<String> {
        let mut lost: Vec<String> = self
            .peers
            .iter()
            .filter(|(_, e)| now.saturating_duration_since(e.last_seen) > timeout)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &lost {
            self.peers.remove(id);
        }
        loop {
            let orphaned: Vec<String> = self
                .peers
                .iter()
                .filter(|(_, e)| {
                    e.via
                        .as_ref()
                        .map(|v| self.direct_addr(v).is_none())
                        .unwrap_or(false)
                })
                .map(|(id, _)| id.clone())
                .collect();
            if orphaned.is_empty() {
                break;
            }
            for id in orphaned {
                self.peers.remove(&id);
                lost.push(id);
            }
        }
        lost
    }

    /// (next-hop peer id, its address) towards `dst`.
    pub fn next_hop(&self, dst: &str) -> Option<(String, SocketAddr)> {
        let e = self.peers.get(dst)?;
        match &e.via {
            None => e.addr.map(|a| (dst.to_string(), a)),
            Some(v) => self.direct_addr(v).map(|a| (v.clone(), a)),
        }
    }

    pub fn neighbors(&self) -> Vec<(String, SocketAddr)> {
        self.peers
            .iter()
            .filter(|(_, e)| e.via.is_none())
            .filter_map(|(id, e)| e.addr.map(|a| (id.clone(), a)))
            .collect()
    }

    pub fn neighbors_except(&self, exclude: Option<&str>) -> Vec<SocketAddr> {
        self.neighbors()
            .into_iter()
            .filter(|(id, _)| Some(id.as_str()) != exclude)
            .map(|(_, a)| a)
            .collect()
    }

    /// Distance vector for `neighbor`, with split horizon (routes learned from it are omitted).
    pub fn announce_for(&self, neighbor: &str) -> Vec<AnnouncedPeer> {
        let with_parent = self.peers.get(neighbor).is_some_and(|n| supports_route_parent(&n.meta.app));
        let mut v: Vec<AnnouncedPeer> = self
            .peers
            .iter()
            .filter(|(id, e)| id.as_str() != neighbor && e.via.as_deref() != Some(neighbor) && e.hops < MAX_HOPS)
            .map(|(id, e)| AnnouncedPeer {
                id: id.clone(),
                name: e.name.clone(),
                hops: e.hops,
                meta: e.meta.clone(),
                status: e.status.clone(),
                // Only what we actually know: a 2-hop peer's parent is its next hop; deeper
                // ones need the parent our next hop reported (the next-hop fallback is a guess).
                parent: match (&e.via, &e.parent) {
                    (Some(v), _) if with_parent && e.hops == 2 => v.clone(),
                    (Some(_), Some(p)) if with_parent => p.clone(),
                    _ => String::new(),
                },
            })
            .collect();
        v.sort_by_key(|p| p.hops);
        v.truncate(MAX_ANNOUNCED);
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
    fn seen_cache_dedupes() {
        let mut s = SeenCache::default();
        assert!(s.insert([1; 16]));
        assert!(!s.insert([1; 16]));
        assert!(s.insert([2; 16]));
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
        assert_eq!(t.next_hop(&c), Some((b.clone(), addr(2))));
        assert!(t.direct_addr(&c).is_none());

        // split horizon: routes learned via B are not announced back to B
        let to_b = t.announce_for(&b);
        assert!(to_b.is_empty());

        // C becomes directly reachable → direct wins
        direct(&mut t, &c, addr(3), now);
        assert_eq!(t.info(&c).unwrap().hop_count, 1);
        assert_eq!(t.next_hop(&c), Some((c.clone(), addr(3))));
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
}
