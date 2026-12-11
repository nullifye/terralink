//! Multi-hop mesh: wire format, distance-vector routing table and duplicate cache.

use crate::{discovery::now_epoch, PeerInfo};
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
    Announce { peers: Vec<AnnouncedPeer> },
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

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct AnnouncedPeer {
    pub id: String,
    pub name: String,
    pub hops: u8,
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
    hops: u8,
    last_seen: Instant,
    last_seen_epoch: u64,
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
        let e = self.peers.get(id)?;
        let (ip, port) = match (&e.via, e.addr) {
            (None, Some(a)) => (a.ip().to_string(), a.port()),
            _ => (String::new(), 0),
        };
        Some(PeerInfo {
            peer_id: id.to_string(),
            display_name: e.name.clone(),
            ip_address: ip,
            port,
            hop_count: e.hops,
            last_seen_epoch: e.last_seen_epoch,
        })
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
        addr: SocketAddr,
        now: Instant,
    ) -> (Option<PeerInfo>, bool) {
        if id == self.local_id {
            return (None, false);
        }
        let name = clean_name(name);
        let epoch = now_epoch();
        let (changed, is_new) = match self.peers.get_mut(id) {
            Some(e) if e.via.is_none() => {
                let mut changed = false;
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
            _ => {
                self.peers.insert(
                    id.to_string(),
                    PeerEntry {
                        name,
                        addr: Some(addr),
                        via: None,
                        hops: 1,
                        last_seen: now,
                        last_seen_epoch: epoch,
                    },
                );
                (true, true)
            }
        };
        (if changed { self.info(id) } else { None }, is_new)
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
    pub fn apply_announce(&mut self, via: &str, list: &[AnnouncedPeer], now: Instant) -> Vec<PeerInfo> {
        if self.direct_addr(via).is_none() {
            return Vec::new();
        }
        self.touch_direct(via, now);
        let epoch = now_epoch();
        let mut changed_ids = Vec::new();
        for p in list.iter().take(MAX_ANNOUNCED) {
            if p.id == self.local_id || p.id == via || !valid_peer_id(&p.id) {
                continue;
            }
            let hops = p.hops.saturating_add(1);
            if hops > MAX_HOPS {
                continue;
            }
            let name = clean_name(&p.name);
            match self.peers.get_mut(&p.id) {
                Some(e) if e.via.is_none() => {}
                Some(e) => {
                    if e.via.as_deref() == Some(via) || hops < e.hops {
                        let changed = e.hops != hops || e.via.as_deref() != Some(via) || e.name != name;
                        e.via = Some(via.to_string());
                        e.hops = hops;
                        e.name = name;
                        e.last_seen = now;
                        e.last_seen_epoch = epoch;
                        if changed {
                            changed_ids.push(p.id.clone());
                        }
                    }
                }
                None => {
                    self.peers.insert(
                        p.id.clone(),
                        PeerEntry {
                            name,
                            addr: None,
                            via: Some(via.to_string()),
                            hops,
                            last_seen: now,
                            last_seen_epoch: epoch,
                        },
                    );
                    changed_ids.push(p.id.clone());
                }
            }
        }
        changed_ids.iter().filter_map(|id| self.info(id)).collect()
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
        let mut v: Vec<AnnouncedPeer> = self
            .peers
            .iter()
            .filter(|(id, e)| id.as_str() != neighbor && e.via.as_deref() != Some(neighbor) && e.hops < MAX_HOPS)
            .map(|(id, e)| AnnouncedPeer {
                id: id.clone(),
                name: e.name.clone(),
                hops: e.hops,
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
        assert!(t.upsert_direct(&b, "Bravo", addr(2), now).1);
        let changed = t.apply_announce(
            &b,
            &[
                AnnouncedPeer { id: c.clone(), name: "Charlie".into(), hops: 1 },
                AnnouncedPeer { id: d.clone(), name: "Delta".into(), hops: 2 },
                AnnouncedPeer { id: a.clone(), name: "self".into(), hops: 1 },
            ],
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
        t.upsert_direct(&c, "Charlie", addr(3), now);
        assert_eq!(t.info(&c).unwrap().hop_count, 1);
        assert_eq!(t.next_hop(&c), Some((c.clone(), addr(3))));
    }

    #[test]
    fn ttl_limits_announced_hops() {
        let (a, b, far) = (pid('a'), pid('b'), pid('f'));
        let now = Instant::now();
        let mut t = RoutingTable::new(&a);
        t.upsert_direct(&b, "B", addr(2), now);
        t.apply_announce(&b, &[AnnouncedPeer { id: far.clone(), name: "F".into(), hops: MAX_HOPS }], now);
        assert!(!t.contains(&far));
    }

    #[test]
    fn prune_removes_routes_through_lost_neighbor() {
        let (a, b, c) = (pid('a'), pid('b'), pid('c'));
        let t0 = Instant::now();
        let mut t = RoutingTable::new(&a);
        t.upsert_direct(&b, "B", addr(2), t0);
        t.apply_announce(&b, &[AnnouncedPeer { id: c.clone(), name: "C".into(), hops: 1 }], t0);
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
