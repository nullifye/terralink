//! Emergency broadcasts and group messages, kept a while and carried to devices that were out
//! of reach when they were sent. Two neighbours that meet tell each other the ids of what they
//! keep, and ask for what they miss; someone who walks between two places so links them.
//!
//! Only 1.2.0+ neighbours over Wi-Fi or Bluetooth take part. Nothing polls: an exchange starts
//! when a neighbour appears, and lists are repeated every `HAVE_EVERY` in case something was lost.

use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// Emergency broadcasts are carried this long after they were sent.
pub const KEEP_BROADCAST_SECS: u64 = 6 * 3600;
/// Group messages are carried this long.
pub const KEEP_GROUP_SECS: u64 = 24 * 3600;
/// How far another device's clock may be behind before its broadcast counts as too old.
pub const CLOCK_SLACK_SECS: u64 = 3600;
/// Most carried at once, and their total size.
pub const MAX_ITEMS: i64 = 500;
pub const MAX_BYTES: i64 = 5 * 1024 * 1024;
/// Most carried from one sender; its oldest go first.
pub const MAX_BROADCASTS_PER_SOURCE: i64 = 20;
pub const MAX_GROUP_PER_SOURCE: i64 = 200;
/// Beyond this many from one sender (unless trusted), carried broadcasts aren't shown here.
pub const MAX_SHOWN_PER_SOURCE: i64 = 2 * MAX_BROADCASTS_PER_SOURCE;
/// Largest item (a part of a group voice message is about 16 KB).
pub const ITEM_BYTES: usize = 24 * 1024;
/// Largest item for a group this device isn't in: text only.
pub const STRANGER_ITEM_BYTES: usize = 8 * 1024;
/// Ids remembered after their content was dropped, so it isn't fetched again.
pub const MAX_REMEMBERED: i64 = 5000;
pub const HAVE_EVERY: Duration = Duration::from_secs(600);
/// A neighbour that says it has just met us is told again, unless it was this recently.
pub const HAVE_GAP: Duration = Duration::from_secs(1);
/// Items asked for, and bytes sent, in one go.
const ASK_ITEMS: usize = 64;
pub const REPLY_BYTES: usize = 32 * 1024;
/// After this without an answer, another neighbour that has the item is asked.
const ASK_TIMEOUT: Duration = Duration::from_secs(15);
/// Times an item goes unanswered before it is given up, until it is offered again.
const MAX_TRIES: u8 = 4;
const MAX_WANTED: usize = 2000;
const MAX_OFFERS: usize = 4;

pub type Id = [u8; 16];

/// `Body::Carry`, between two neighbours.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum CarryOp {
    /// "I keep these" (16 bytes each), emergencies first. With `met`, the sender has only just
    /// met this device, and wants its list too: it may have been away without it noticing.
    Have {
        met: bool,
        #[serde(with = "serde_bytes")]
        ids: Vec<u8>,
    },
    /// "Send me these." Answered by one `Items`, with as many as fit.
    Want {
        #[serde(with = "serde_bytes")]
        ids: Vec<u8>,
    },
    Items { items: Vec<CarriedItem> },
}

/// A message on its way by hand: the sender's own signed (and for groups sealed) body.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct CarriedItem {
    #[serde(with = "serde_bytes")]
    pub id: Vec<u8>,
    pub src: String,
    /// Seconds it is still carried: no clocks to agree on.
    pub left: u32,
    /// `mesh::Body` as MessagePack.
    #[serde(with = "serde_bytes")]
    pub body: Vec<u8>,
}

pub fn join_ids(ids: &[Id]) -> Vec<u8> {
    ids.concat()
}

pub fn split_ids(bytes: &[u8]) -> Vec<Id> {
    bytes.chunks_exact(16).take(MAX_ITEMS as usize).filter_map(|c| c.try_into().ok()).collect()
}

struct Want {
    /// Place in the line: offers come emergencies first.
    order: u64,
    asked: Option<(String, Instant)>,
    /// Neighbours that have it, the next to ask first.
    offers: Vec<String>,
    unanswered: u8,
}

/// What this device misses and who has it. Each item is asked of one neighbour at a time.
#[derive(Default)]
pub struct Wanted {
    items: HashMap<Id, Want>,
    next: u64,
}

impl Wanted {
    /// `from` has `ids`, which this device misses.
    pub fn offered(&mut self, from: &str, ids: &[Id]) {
        for id in ids {
            if self.items.len() >= MAX_WANTED && !self.items.contains_key(id) {
                return;
            }
            self.next += 1;
            let order = self.next;
            let w = self.items.entry(*id).or_insert(Want { order, asked: None, offers: Vec::new(), unanswered: 0 });
            if w.offers.len() < MAX_OFFERS && !w.offers.iter().any(|o| o == from) {
                w.offers.push(from.to_string());
            }
        }
    }

    /// What to ask `peer` for now; nothing while it still owes an answer.
    pub fn ask(&mut self, peer: &str, now: Instant) -> Vec<Id> {
        if self.items.values().any(|w| w.asked.as_ref().is_some_and(|(p, _)| p == peer)) {
            return Vec::new();
        }
        let mut ids: Vec<(u64, Id)> = self
            .items
            .iter()
            .filter(|(_, w)| w.asked.is_none() && w.offers.iter().any(|o| o == peer))
            .map(|(id, w)| (w.order, *id))
            .collect();
        ids.sort_unstable();
        ids.truncate(ASK_ITEMS);
        for (_, id) in &ids {
            if let Some(w) = self.items.get_mut(id) {
                w.asked = Some((peer.to_string(), now));
            }
        }
        ids.into_iter().map(|(_, id)| id).collect()
    }

    /// True when `id` was asked of `peer`: nothing else is taken from it.
    pub fn is_asked(&self, id: &Id, peer: &str) -> bool {
        self.items.get(id).and_then(|w| w.asked.as_ref()).is_some_and(|(p, _)| p == peer)
    }

    /// `peer` answered with `good` items and `bad` (unusable) ones. The rest can be asked for
    /// again, unless it sent nothing at all.
    pub fn answered(&mut self, peer: &str, good: &[Id], bad: &[Id]) {
        for id in good {
            self.items.remove(id);
        }
        let nothing = good.is_empty() && bad.is_empty();
        for (id, w) in self.items.iter_mut() {
            if w.asked.as_ref().is_some_and(|(p, _)| p == peer) {
                w.asked = None;
                if nothing || bad.contains(id) {
                    w.offers.retain(|o| o != peer);
                }
            }
        }
        self.items.retain(|_, w| !w.offers.is_empty());
    }

    /// It arrived some other way.
    pub fn got(&mut self, id: &Id) {
        self.items.remove(id);
    }

    /// Moves on from neighbours that didn't answer, or didn't hear the question. Returns whom to
    /// ask now: another one, or the same again.
    pub fn timed_out(&mut self, now: Instant) -> Vec<String> {
        let mut others: Vec<String> = Vec::new();
        for w in self.items.values_mut() {
            let late = w.asked.as_ref().filter(|(_, at)| now.saturating_duration_since(*at) >= ASK_TIMEOUT);
            let Some((peer, _)) = late.cloned() else { continue };
            w.asked = None;
            w.unanswered += 1;
            if let Some(i) = w.offers.iter().position(|o| *o == peer) {
                let o = w.offers.remove(i);
                w.offers.push(o);
            }
            if let Some(next) = w.offers.first().filter(|o| w.unanswered < MAX_TRIES && !others.contains(o)) {
                others.push(next.clone());
            }
        }
        self.items.retain(|_, w| !w.offers.is_empty() && w.unanswered < MAX_TRIES);
        others
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(n: u8) -> Vec<Id> {
        (0..n).map(|i| [i; 16]).collect()
    }

    #[test]
    fn each_item_is_asked_of_one_neighbour_in_order() {
        let now = Instant::now();
        let mut w = Wanted::default();
        let all = ids(100);
        w.offered("a", &all);
        w.offered("b", &all);
        let first = w.ask("a", now);
        assert_eq!(first, all[..64], "emergencies lead the list");
        assert!(w.ask("a", now).is_empty(), "one question at a time");
        assert_eq!(w.ask("b", now), all[64..]);
        assert!(w.is_asked(&all[0], "a") && !w.is_asked(&all[0], "b"));
        // Part of it fitted; the rest is asked for again.
        w.answered("a", &first[..10], &[]);
        assert_eq!(w.ask("a", now), all[10..64]);
    }

    #[test]
    fn another_neighbour_is_asked_after_silence_or_rubbish() {
        let now = Instant::now();
        let mut w = Wanted::default();
        let one = ids(1);
        w.offered("a", &one);
        w.offered("b", &one);
        assert_eq!(w.ask("a", now), one);
        assert!(w.timed_out(now + Duration::from_secs(14)).is_empty());
        assert_eq!(w.timed_out(now + Duration::from_secs(15)), vec!["b".to_string()]);
        assert_eq!(w.ask("b", now), one);
        w.answered("b", &[], &one);
        // Only "a" is left: the question may have been lost, so it is asked again, not for ever.
        for n in 0..3 {
            assert_eq!(w.ask("a", now), one, "try {n}");
            let again = w.timed_out(now + ASK_TIMEOUT);
            assert_eq!(again.len(), usize::from(n < 2));
        }
        assert!(w.items.is_empty());
        // An empty answer ends it too, rather than asking for ever.
        w.offered("c", &one);
        w.ask("c", now);
        w.answered("c", &[], &[]);
        assert!(w.items.is_empty());
    }

    #[test]
    fn offers_are_bounded() {
        let mut w = Wanted::default();
        let many: Vec<Id> = (0..5000u32).map(|i| { let mut b = [0; 16]; b[..4].copy_from_slice(&i.to_be_bytes()); b }).collect();
        w.offered("a", &many);
        assert_eq!(w.items.len(), MAX_WANTED);
        assert_eq!(split_ids(&join_ids(&many)).len(), MAX_ITEMS as usize);
        assert_eq!(split_ids(&[1; 40]).len(), 2);
    }
}
