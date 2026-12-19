//! Anti-spam and flood protection. No background work: every limit is a lazily refilled
//! token bucket kept in a bounded LRU map, evaluated only when traffic arrives.
//!
//! Policy (personal, not mesh-wide):
//! * A **blocked** peer's traffic never reaches this user, but is still relayed for others.
//! * **Trusted** peers are exempt from the delivery limits below.
//! * **Delivery limits** (traffic addressed to this user), per authenticated sender:
//!   direct messages, broadcasts, incoming handshakes and call invites.
//! * **Mesh limits** (apply to everyone, trusted or not), protecting the network itself:
//!   per neighbour link (cheap identities can't bypass it) and per relayed source.

use lru::LruCache;
use std::{
    collections::HashSet,
    num::NonZeroUsize,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, RwLock,
    },
};

const LRU_CAPACITY: usize = 256;

/// Token-bucket parameters: burst capacity and refill rate (tokens per second).
#[derive(Clone, Copy, Debug)]
pub struct Rate {
    pub capacity: f32,
    pub per_sec: f32,
}

/// Direct messages: bursts of 10, then one every 2 s; emptying the bucket mutes for 60 s.
pub const MESSAGES: Rate = Rate { capacity: 10.0, per_sec: 0.5 };
pub const MESSAGE_MUTE_MS: u64 = 60_000;
/// Emergency broadcasts from one source (delivered and relayed): 10, then one per 5 s.
pub const BROADCASTS: Rate = Rate { capacity: 10.0, per_sec: 0.2 };
/// Incoming Noise handshakes started by one source: 6, then one per 10 s.
pub const HANDSHAKES: Rate = Rate { capacity: 6.0, per_sec: 0.1 };
/// Minimum spacing between call invites from one caller.
pub const CALL_INVITE_GAP_MS: u64 = 15_000;
/// Everything arriving over one neighbour's TCP link.
pub const LINK: Rate = Rate { capacity: 300.0, per_sec: 60.0 };
/// Voice frames of a call over one neighbour's Bluetooth link (50 a second, or 25 on a slow
/// link), counted apart from `LINK` so a call never starves chat and call signals.
/// A neighbour that relays calls for others carries a few streams, so this allows about two.
pub const VOICE: Rate = Rate { capacity: 200.0, per_sec: 110.0 };
/// Voice packets from one source that this node relays towards someone further away.
pub const VOICE_RELAY: Rate = Rate { capacity: 120.0, per_sec: 60.0 };
/// Group messages from one source (delivered and relayed): 20, then one a second.
pub const GROUPS: Rate = Rate { capacity: 20.0, per_sec: 1.0 };
/// Unicast envelopes from one source relayed through this node.
pub const RELAY: Rate = Rate { capacity: 60.0, per_sec: 10.0 };
/// Mail deposited here by one device for others (a voice message is up to 7 pieces).
pub const MAIL: Rate = Rate { capacity: 40.0, per_sec: 0.5 };
/// Pings answered for one device.
pub const PINGS: Rate = Rate { capacity: 10.0, per_sec: 1.0 };

#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens: f32,
    at_ms: u64,
}

impl Bucket {
    fn full(rate: Rate, now_ms: u64) -> Self {
        Self { tokens: rate.capacity, at_ms: now_ms }
    }

    /// Refills lazily, then takes one token if available.
    fn take(&mut self, rate: Rate, now_ms: u64) -> bool {
        let elapsed = now_ms.saturating_sub(self.at_ms) as f32 / 1000.0;
        self.tokens = (self.tokens + elapsed * rate.per_sec).min(rate.capacity);
        self.at_ms = now_ms;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PeerRateState {
    msg: Bucket,
    cooldown_until_ms: u64,
    last_call_invite_ms: Option<u64>,
    broadcast: Bucket,
    handshake: Bucket,
}

impl PeerRateState {
    fn new(now_ms: u64) -> Self {
        Self {
            msg: Bucket::full(MESSAGES, now_ms),
            cooldown_until_ms: 0,
            last_call_invite_ms: None,
            broadcast: Bucket::full(BROADCASTS, now_ms),
            handshake: Bucket::full(HANDSHAKES, now_ms),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// Over the message limit: muted for a minute (the sender's retries get through later).
    Cooldown,
}

pub struct AntiSpamGuard {
    blocked: RwLock<HashSet<String>>,
    trusted: RwLock<HashSet<String>>,
    trusted_only: AtomicBool,
    peers: Mutex<LruCache<String, PeerRateState>>,
    links: Mutex<LruCache<String, Bucket>>,
    voices: Mutex<LruCache<String, Bucket>>,
    relays: Mutex<LruCache<String, Bucket>>,
    voice_relays: Mutex<LruCache<String, Bucket>>,
    groups: Mutex<LruCache<String, Bucket>>,
    mail: Mutex<LruCache<String, Bucket>>,
    pings: Mutex<LruCache<String, Bucket>>,
}

fn lru<V>() -> Mutex<LruCache<String, V>> {
    Mutex::new(LruCache::new(NonZeroUsize::new(LRU_CAPACITY).expect("non-zero")))
}

impl AntiSpamGuard {
    pub fn new(blocked: HashSet<String>, trusted: HashSet<String>, trusted_only: bool) -> Self {
        Self {
            blocked: RwLock::new(blocked),
            trusted: RwLock::new(trusted),
            trusted_only: AtomicBool::new(trusted_only),
            peers: lru(),
            links: lru(),
            voices: lru(),
            relays: lru(),
            voice_relays: lru(),
            groups: lru(),
            mail: lru(),
            pings: lru(),
        }
    }

    pub fn is_blocked(&self, peer: &str) -> bool {
        self.blocked.read().map(|b| b.contains(peer)).unwrap_or(false)
    }

    pub fn is_trusted(&self, peer: &str) -> bool {
        self.trusted.read().map(|t| t.contains(peer)).unwrap_or(false)
    }

    /// Everyone trusted (a blocked peer never is).
    pub fn trusted_peers(&self) -> Vec<String> {
        self.trusted.read().map(|t| t.iter().cloned().collect()).unwrap_or_default()
    }

    pub fn trusted_only(&self) -> bool {
        self.trusted_only.load(Ordering::Relaxed)
    }

    pub fn set_trusted_only(&self, on: bool) {
        self.trusted_only.store(on, Ordering::Relaxed);
    }

    /// Blocking clears trust and vice versa (mirrors the database rules).
    pub fn set_blocked(&self, peer: &str, blocked: bool) {
        if let Ok(mut b) = self.blocked.write() {
            if blocked {
                b.insert(peer.to_string());
            } else {
                b.remove(peer);
            }
        }
        if blocked {
            if let Ok(mut t) = self.trusted.write() {
                t.remove(peer);
            }
        }
    }

    pub fn set_trusted(&self, peer: &str, trusted: bool) {
        if let Ok(mut t) = self.trusted.write() {
            if trusted {
                t.insert(peer.to_string());
            } else {
                t.remove(peer);
            }
        }
        if trusted {
            if let Ok(mut b) = self.blocked.write() {
                b.remove(peer);
            }
        }
        if let Ok(mut p) = self.peers.lock() {
            p.pop(peer); // fresh limits if trust is later removed
        }
    }

    fn with_peer<R>(&self, peer: &str, now_ms: u64, f: impl FnOnce(&mut PeerRateState) -> R) -> Option<R> {
        let mut p = self.peers.lock().ok()?;
        if !p.contains(peer) {
            p.put(peer.to_string(), PeerRateState::new(now_ms));
        }
        p.get_mut(peer).map(f)
    }

    /// A new direct message from `peer` (retries of already-stored messages must not be counted).
    pub fn allow_message(&self, peer: &str, now_ms: u64) -> Verdict {
        if self.is_trusted(peer) {
            return Verdict::Allow;
        }
        self.with_peer(peer, now_ms, |s| {
            if now_ms < s.cooldown_until_ms {
                return Verdict::Cooldown;
            }
            if s.msg.take(MESSAGES, now_ms) {
                Verdict::Allow
            } else {
                s.cooldown_until_ms = now_ms + MESSAGE_MUTE_MS;
                Verdict::Cooldown
            }
        })
        .unwrap_or(Verdict::Allow)
    }

    pub fn allow_call_invite(&self, peer: &str, now_ms: u64) -> bool {
        if self.is_trusted(peer) {
            return true;
        }
        self.with_peer(peer, now_ms, |s| {
            let ok = s
                .last_call_invite_ms
                .is_none_or(|t| now_ms.saturating_sub(t) >= CALL_INVITE_GAP_MS);
            if ok {
                s.last_call_invite_ms = Some(now_ms);
            }
            ok
        })
        .unwrap_or(true)
    }

    /// The user answered this peer's call: lift the invite cooldown (it targets unwanted ringing).
    pub fn call_answered(&self, peer: &str) {
        if let Ok(mut p) = self.peers.lock() {
            if let Some(s) = p.get_mut(peer) {
                s.last_call_invite_ms = None;
            }
        }
    }

    /// Broadcasts from `src` (checked once per broadcast, covering delivery and relaying).
    pub fn allow_broadcast(&self, src: &str, now_ms: u64) -> bool {
        if self.is_trusted(src) {
            return true;
        }
        self.with_peer(src, now_ms, |s| s.broadcast.take(BROADCASTS, now_ms)).unwrap_or(true)
    }

    /// An incoming handshake initiation addressed to this node.
    pub fn allow_handshake(&self, src: &str, now_ms: u64) -> bool {
        if self.is_trusted(src) {
            return true;
        }
        self.with_peer(src, now_ms, |s| s.handshake.take(HANDSHAKES, now_ms)).unwrap_or(true)
    }

    /// Mail `src` deposits here for someone else.
    pub fn allow_mail(&self, src: &str, now_ms: u64) -> bool {
        self.is_trusted(src) || take(&self.mail, src, MAIL, now_ms)
    }

    /// A ping from `src` that this node answers.
    pub fn allow_ping(&self, src: &str, now_ms: u64) -> bool {
        take(&self.pings, src, PINGS, now_ms)
    }

    /// Any frame received over a neighbour's link (mesh limit; applies to everyone).
    pub fn allow_link(&self, neighbor: &str, now_ms: u64) -> bool {
        take(&self.links, neighbor, LINK, now_ms)
    }

    /// A voice frame over a neighbour's Bluetooth link (its own limit, apart from `allow_link`).
    pub fn allow_voice(&self, neighbor: &str, now_ms: u64) -> bool {
        take(&self.voices, neighbor, VOICE, now_ms)
    }

    /// A unicast envelope from `src` that this node relays for someone else (mesh limit).
    pub fn allow_relay(&self, src: &str, now_ms: u64) -> bool {
        take(&self.relays, src, RELAY, now_ms)
    }

    /// A voice packet from `src` that this node relays for someone else's call.
    pub fn allow_voice_relay(&self, src: &str, now_ms: u64) -> bool {
        take(&self.voice_relays, src, VOICE_RELAY, now_ms)
    }

    /// A group message flood, keyed like broadcasts by (link, source). Trusted sources pass.
    pub fn allow_group(&self, key: &str, src: &str, now_ms: u64) -> bool {
        self.is_trusted(src) || take(&self.groups, key, GROUPS, now_ms)
    }
}

fn take(map: &Mutex<LruCache<String, Bucket>>, key: &str, rate: Rate, now_ms: u64) -> bool {
    let Ok(mut m) = map.lock() else { return true };
    if let Some(b) = m.get_mut(key) {
        return b.take(rate, now_ms);
    }
    let mut b = Bucket::full(rate, now_ms);
    let ok = b.take(rate, now_ms);
    m.put(key.to_string(), b);
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard() -> AntiSpamGuard {
        AntiSpamGuard::new(HashSet::new(), HashSet::new(), false)
    }

    #[test]
    fn message_burst_then_cooldown_then_recovery() {
        let g = guard();
        for i in 0..10 {
            assert_eq!(g.allow_message("p", 1000 + i), Verdict::Allow, "msg {i}");
        }
        // 11th within the same second → muted for 60 s
        assert_eq!(g.allow_message("p", 1100), Verdict::Cooldown);
        assert_eq!(g.allow_message("p", 30_000), Verdict::Cooldown);
        assert_eq!(g.allow_message("p", 61_099), Verdict::Cooldown);
        // after the mute the bucket has refilled (60 s × 0.5/s, capped at 10)
        assert_eq!(g.allow_message("p", 61_200), Verdict::Allow);
        // other peers are unaffected
        assert_eq!(g.allow_message("q", 1100), Verdict::Allow);
    }

    #[test]
    fn steady_rate_is_allowed() {
        let g = guard();
        // one message every 2 s forever never trips the limit
        for i in 0..100u64 {
            assert_eq!(g.allow_message("p", i * 2000), Verdict::Allow);
        }
    }

    #[test]
    fn trusted_peers_are_exempt_and_block_clears_trust() {
        let g = guard();
        g.set_trusted("t", true);
        for i in 0..50 {
            assert_eq!(g.allow_message("t", i), Verdict::Allow);
            assert!(g.allow_call_invite("t", i));
        }
        g.set_blocked("t", true);
        assert!(g.is_blocked("t") && !g.is_trusted("t"));
        g.set_trusted("t", true);
        assert!(!g.is_blocked("t") && g.is_trusted("t"));
    }

    #[test]
    fn call_invites_need_15s_spacing() {
        let g = guard();
        assert!(g.allow_call_invite("p", 0));
        assert!(!g.allow_call_invite("p", 14_999));
        assert!(g.allow_call_invite("p", 15_000));
        assert!(!g.allow_call_invite("p", 20_000));
        // after an answered call the caller can redial immediately
        g.call_answered("p");
        assert!(g.allow_call_invite("p", 20_001));
    }

    #[test]
    fn broadcast_handshake_link_and_relay_limits() {
        let g = guard();
        assert!((0..10).all(|i| g.allow_broadcast("s", i)));
        assert!(!g.allow_broadcast("s", 20));
        assert!(g.allow_broadcast("s", 5_100)); // refilled one after 5 s
        assert!((0..6).all(|i| g.allow_handshake("s", i)));
        assert!(!g.allow_handshake("s", 10));
        assert!((0..300).all(|i| g.allow_link("n", i / 100)));
        assert!(!g.allow_link("n", 3));
        assert!((0..60).all(|_| g.allow_relay("r", 0)));
        assert!(!g.allow_relay("r", 0));
        assert!(g.allow_relay("r", 100));
    }

    #[test]
    fn state_is_bounded() {
        let g = guard();
        for i in 0..10_000 {
            g.allow_message(&format!("spoof-{i}"), 0);
            g.allow_link(&format!("n-{i}"), 0);
        }
        assert_eq!(g.peers.lock().unwrap().len(), LRU_CAPACITY);
        assert_eq!(g.links.lock().unwrap().len(), LRU_CAPACITY);
    }
}
