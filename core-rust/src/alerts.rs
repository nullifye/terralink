//! Loud alerts between trusted people (1.1.0): Ring (one person) and SOS (everyone trusted).

use crate::{mesh::AlertOp, SharedLocation};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    f32::consts::TAU,
    time::{Duration, Instant},
};

/// What a loud alert is for.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AlertKind {
    /// One person wants this device found, or its owner's attention.
    Ring,
    /// Someone who trusts this device's owner needs help.
    Sos,
}

/// How an alert stands on one device.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlertState {
    /// Not answered yet, or out of reach.
    Waiting,
    Sounding,
    /// Shown without the loud sound: in a call, or loud alerts are off there.
    OnScreen,
    /// Android's "Total silence" mutes every app.
    TotalSilence,
    /// Someone there switched the sound off.
    Silenced,
    OnMyWay,
    /// It sounded for its whole time and nobody touched it.
    Finished,
    /// Ring only: nothing came back.
    NoAnswer,
    /// SOS only: an older TerraLink, which gets the message but can't sound.
    MessageOnly,
    /// The sender called it off.
    Stopped,
}

/// An alert from someone else, as the app shows it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize), serde(rename_all = "camelCase"))]
pub struct LoudAlert {
    pub id: u32,
    pub peer_id: String,
    pub name: String,
    pub kind: AlertKind,
    /// False when loud alerts are off here: show it as an ordinary notification.
    pub loud: bool,
    pub sound_secs: u32,
    pub started_epoch: u64,
    pub location: Option<SharedLocation>,
    /// False once the sender called it off or it ran out: stop the sound, take it off the screen.
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize), serde(rename_all = "camelCase"))]
pub struct AlertPerson {
    pub peer_id: String,
    pub name: String,
    pub state: AlertState,
}

/// This device's own SOS.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize), serde(rename_all = "camelCase"))]
pub struct ActiveSos {
    pub started_epoch: u64,
    pub location: Option<SharedLocation>,
    pub people: Vec<AlertPerson>,
}

/// The words for a state, the same on every app.
pub fn alert_state_label(kind: AlertKind, state: AlertState) -> String {
    use AlertState::*;
    let ring = kind == AlertKind::Ring;
    match state {
        Waiting if ring => "Reaching their device…",
        Waiting => "Waiting",
        Sounding if ring => "Ringing",
        Sounding => "Sounding",
        OnScreen => "Shown without the loud sound",
        TotalSilence => "Can't sound: Total silence is on",
        Silenced if ring => "They stopped it",
        Silenced => "Silenced",
        OnMyWay => "On my way",
        Finished if ring => "It rang, but nobody stopped it",
        Finished => "It sounded, no reply yet",
        NoAnswer => "No answer. Their device rings only for people they trust.",
        MessageOnly => "Message only (older TerraLink)",
        Stopped => "Stopped",
    }
    .to_string()
}

pub const RING_SECS: u32 = 60;
pub const SOS_SECS: u32 = 120;
/// An SOS ends by itself after this.
pub const SOS_TTL: Duration = Duration::from_secs(2 * 3600);
const RING_TTL: Duration = Duration::from_secs(5 * 60);
/// At most one new alert of a kind per sender in this time, trusted or not.
pub const START_GAP: Duration = Duration::from_secs(15);
const TRIES: u8 = 3;
const RETRY: Duration = Duration::from_secs(4);
/// Across LoRa, and for an SOS nobody there answered.
const SLOW_RETRY: Duration = Duration::from_secs(60);
const MAX_INCOMING: usize = 32;
/// How long past its time a sound may go without word before it counts as over.
const FINISH_GRACE: Duration = Duration::from_secs(20);

pub fn sound_secs(kind: AlertKind) -> u32 {
    match kind {
        AlertKind::Ring => RING_SECS,
        AlertKind::Sos => SOS_SECS,
    }
}

/// How a device can be reached now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    Away,
    /// Too old to understand alerts.
    Old,
    Slow,
    Good,
}

/// What the node has to do next.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    Send(String, AlertOp),
    /// An incoming alert is new, changed or over (the name is filled in by the node).
    Incoming(LoudAlert),
    /// One of ours changed on a device.
    State(String, AlertKind, AlertState),
    /// Our SOS ran out.
    SosOver,
}

struct Person {
    state: AlertState,
    present: bool,
    /// Quick attempts left.
    owed: u8,
    /// Copies of a newer location still to send.
    updates: u8,
    next: Instant,
    since: Instant,
    /// A start went out, so it has to be called off too.
    alerted: bool,
    /// It answered at least once.
    answered: bool,
}

impl Person {
    fn new(next: Instant) -> Self {
        Self {
            state: AlertState::Waiting,
            present: false,
            owed: 0,
            updates: 0,
            next,
            since: next,
            alerted: false,
            answered: false,
        }
    }
}

struct Outgoing {
    id: u32,
    kind: AlertKind,
    started: Instant,
    started_epoch: u64,
    location: Option<SharedLocation>,
    /// Called off: what's left is telling everyone.
    ended: bool,
    people: BTreeMap<String, Person>,
}

fn set(p: &mut Person, state: AlertState, now: Instant, peer: &str, kind: AlertKind, out: &mut Vec<Out>) {
    p.state = state;
    p.since = now;
    out.push(Out::State(peer.into(), kind, state));
}

impl Outgoing {
    fn start_op(&self) -> AlertOp {
        AlertOp::Start {
            id: self.id,
            kind: self.kind,
            epoch: self.started_epoch,
            location: self.location.map(|l| (l.latitude, l.longitude, l.accuracy_m)),
        }
    }

    fn end(&mut self, now: Instant) {
        self.ended = true;
        self.people.retain(|_, p| p.alerted);
        for p in self.people.values_mut() {
            p.owed = TRIES;
            p.next = now;
        }
    }

    fn tick(&mut self, now: Instant, reach: &dyn Fn(&str) -> Reach, out: &mut Vec<Out>) {
        let (id, kind, start) = (self.id, self.kind, self.start_op());
        let ended = self.ended;
        let young = now.saturating_duration_since(self.started) < RETRY * u32::from(TRIES);
        for (peer, p) in self.people.iter_mut() {
            if !ended
                && p.state == AlertState::Sounding
                && now.saturating_duration_since(p.since) > Duration::from_secs(sound_secs(kind).into()) + FINISH_GRACE
            {
                set(p, AlertState::Finished, now, peer, kind, out);
            }
            let r = reach(peer);
            if r == Reach::Away {
                p.present = false;
                if kind == AlertKind::Ring && p.state == AlertState::Waiting && !young && !ended {
                    set(p, AlertState::NoAnswer, now, peer, kind, out);
                }
                continue;
            }
            if r == Reach::Old {
                if p.state == AlertState::Waiting && !ended {
                    let state = if kind == AlertKind::Sos { AlertState::MessageOnly } else { AlertState::NoAnswer };
                    set(p, state, now, peer, kind, out);
                }
                continue;
            }
            if p.state == AlertState::MessageOnly {
                p.state = AlertState::Waiting; // updated meanwhile
            }
            if !p.present {
                p.present = true;
                p.owed = if r == Reach::Slow { 1 } else { TRIES };
                p.next = p.next.max(now);
            }
            if now < p.next {
                continue;
            }
            let pace = if r == Reach::Slow { SLOW_RETRY } else { RETRY };
            if ended {
                if p.state == AlertState::Stopped {
                    continue;
                }
                if p.owed > 0 || (kind == AlertKind::Sos && p.answered) {
                    out.push(Out::Send(peer.clone(), AlertOp::Stop { id }));
                    p.next = now + if p.owed > 0 { pace } else { SLOW_RETRY };
                    p.owed = p.owed.saturating_sub(1);
                } else {
                    p.state = AlertState::Stopped; // never heard from: nothing to call off
                }
            } else if p.state == AlertState::Waiting {
                if p.owed > 0 || kind == AlertKind::Sos {
                    out.push(Out::Send(peer.clone(), start.clone()));
                    p.alerted = true;
                    p.next = now + if p.owed > 0 { pace } else { SLOW_RETRY };
                    p.owed = p.owed.saturating_sub(1);
                } else {
                    set(p, AlertState::NoAnswer, now, peer, kind, out);
                }
            } else if p.updates > 0 {
                out.push(Out::Send(peer.clone(), start.clone()));
                p.updates -= 1;
                p.next = now + pace;
            }
        }
    }

    /// Nothing left to say to anyone.
    fn done(&self, now: Instant) -> bool {
        let age = now.saturating_duration_since(self.started);
        match self.kind {
            AlertKind::Ring if !self.ended => age > RING_TTL,
            AlertKind::Sos if !self.ended => false,
            _ => age > SOS_TTL || self.people.values().all(|p| p.state == AlertState::Stopped),
        }
    }
}

struct Incoming {
    peer: String,
    id: u32,
    kind: AlertKind,
    at: Instant,
    started_epoch: u64,
    location: Option<SharedLocation>,
    loud: bool,
    /// What the app said it did; none yet = nothing to answer.
    state: Option<AlertState>,
    ended: bool,
}

impl Incoming {
    fn shown(&self) -> Out {
        Out::Incoming(LoudAlert {
            id: self.id,
            peer_id: self.peer.clone(),
            name: String::new(),
            kind: self.kind,
            loud: self.loud,
            sound_secs: sound_secs(self.kind),
            started_epoch: self.started_epoch,
            location: self.location,
            active: !self.ended,
        })
    }
}

/// The alerts of this device, both ways. Knows nothing about the network: the node passes in the
/// time and who can be reached, and carries out what comes back. Nothing is ever queued for later
/// delivery, so a device can't start ringing hours after the fact.
#[derive(Default)]
pub struct Alerts {
    incoming: VecDeque<Incoming>,
    last_in: HashMap<(String, AlertKind), Instant>,
    last_ring: HashMap<String, Instant>,
    rings: BTreeMap<String, Outgoing>,
    sos: Option<Outgoing>,
}

impl Alerts {
    // ---- From others (the node has checked that the sender is trusted) ----

    pub fn on_start(
        &mut self,
        now: Instant,
        peer: &str,
        (id, kind, started_epoch, location): (u32, AlertKind, u64, Option<SharedLocation>),
        loud: bool,
    ) -> Vec<Out> {
        let mut out = Vec::new();
        if let Some(a) = self.incoming.iter_mut().find(|a| a.peer == peer && a.id == id) {
            // A repeat: our answer was lost, or it has a newer location.
            if a.ended {
                out.push(Out::Send(peer.into(), AlertOp::State { id, state: AlertState::Stopped }));
                return out;
            }
            if location.is_some() && a.location != location {
                a.location = location;
                out.push(a.shown());
            }
            if let Some(state) = a.state {
                out.push(Out::Send(peer.into(), AlertOp::State { id, state }));
            }
            return out;
        }
        let key = (peer.to_string(), kind);
        if self.last_in.get(&key).is_some_and(|t| now.saturating_duration_since(*t) < START_GAP) {
            return out;
        }
        self.last_in.retain(|_, t| now.saturating_duration_since(*t) < START_GAP);
        self.last_in.insert(key, now);
        for old in self.incoming.iter_mut().filter(|a| a.peer == peer && a.kind == kind && !a.ended) {
            old.ended = true;
            out.push(old.shown());
        }
        if self.incoming.len() >= MAX_INCOMING {
            if let Some(old) = self.incoming.pop_front().filter(|a| !a.ended) {
                out.push(Incoming { ended: true, ..old }.shown());
            }
        }
        let new = Incoming {
            peer: peer.into(),
            id,
            kind,
            at: now,
            started_epoch,
            location,
            loud,
            state: None,
            ended: false,
        };
        out.push(new.shown());
        self.incoming.push_back(new);
        out
    }

    pub fn on_stop(&mut self, peer: &str, id: u32) -> Vec<Out> {
        let mut out = vec![Out::Send(peer.into(), AlertOp::State { id, state: AlertState::Stopped })];
        if let Some(a) = self.incoming.iter_mut().find(|a| a.peer == peer && a.id == id && !a.ended) {
            a.ended = true;
            out.push(a.shown());
        }
        out
    }

    /// What the app did with an alert, or what the person here answered.
    pub fn report(&mut self, peer: &str, id: u32, state: AlertState) -> Vec<Out> {
        use AlertState::*;
        if !matches!(state, Sounding | OnScreen | TotalSilence | Silenced | OnMyWay | Finished) {
            return Vec::new();
        }
        let Some(a) = self.incoming.iter_mut().find(|a| a.peer == peer && a.id == id && !a.ended) else {
            return Vec::new();
        };
        // A person's answer outlasts whatever the sound does afterwards.
        if a.state == Some(OnMyWay) || (a.state == Some(Silenced) && state != OnMyWay) {
            return Vec::new();
        }
        a.state = Some(state);
        vec![Out::Send(peer.into(), AlertOp::State { id, state })]
    }

    /// The sender is no longer trusted: whatever they started ends here.
    pub fn end_from(&mut self, peer: &str) -> Vec<Out> {
        self.incoming
            .iter_mut()
            .filter(|a| a.peer == peer && !a.ended)
            .map(|a| {
                a.ended = true;
                a.shown()
            })
            .collect()
    }

    /// Alerts still showing, newest first.
    pub fn active_incoming(&self) -> Vec<LoudAlert> {
        self.incoming
            .iter()
            .rev()
            .filter(|a| !a.ended)
            .filter_map(|a| match a.shown() {
                Out::Incoming(l) => Some(l),
                _ => None,
            })
            .collect()
    }

    // ---- Ours -----------------------------------------------------------------

    pub fn ring(&mut self, now: Instant, epoch: u64, id: u32, peer: &str) {
        // Too soon after the last one: wait, or the other side would ignore it.
        let earliest = self.last_ring.get(peer).map_or(now, |t| (*t + START_GAP + RETRY).max(now));
        self.last_ring.retain(|_, t| now.saturating_duration_since(*t) < START_GAP * 2);
        self.last_ring.insert(peer.into(), earliest);
        let people = BTreeMap::from([(peer.to_string(), Person::new(earliest))]);
        let ring =
            Outgoing { id, kind: AlertKind::Ring, started: earliest, started_epoch: epoch, location: None, ended: false, people };
        self.rings.insert(peer.into(), ring);
    }

    pub fn stop_ring(&mut self, now: Instant, peer: &str) -> Vec<Out> {
        let Some(r) = self.rings.get_mut(peer).filter(|r| !r.ended) else { return Vec::new() };
        r.end(now);
        vec![Out::State(peer.into(), AlertKind::Ring, AlertState::Stopped)]
    }

    pub fn ring_state(&self, peer: &str) -> Option<AlertState> {
        self.rings.get(peer).filter(|r| !r.ended).and_then(|r| r.people.get(peer)).map(|p| p.state)
    }

    pub fn start_sos(&mut self, started: Instant, epoch: u64, id: u32, location: Option<SharedLocation>) {
        self.sos = Some(Outgoing {
            id,
            kind: AlertKind::Sos,
            started,
            started_epoch: epoch,
            location,
            ended: false,
            people: BTreeMap::new(),
        });
    }

    pub fn set_sos_location(&mut self, location: SharedLocation) -> bool {
        let Some(s) = self.sos.as_mut().filter(|s| !s.ended) else { return false };
        s.location = Some(location);
        for p in s.people.values_mut().filter(|p| p.alerted) {
            p.updates = 2;
        }
        true
    }

    /// (id, started, location) of an active SOS.
    pub fn sos(&self) -> Option<(u32, u64, Option<SharedLocation>)> {
        self.sos.as_ref().filter(|s| !s.ended).map(|s| (s.id, s.started_epoch, s.location))
    }

    pub fn sos_people(&self) -> Vec<(String, AlertState)> {
        self.sos
            .as_ref()
            .filter(|s| !s.ended)
            .map(|s| s.people.iter().map(|(id, p)| (id.clone(), p.state)).collect())
            .unwrap_or_default()
    }

    pub fn end_sos(&mut self, now: Instant) -> bool {
        let Some(s) = self.sos.as_mut().filter(|s| !s.ended) else { return false };
        s.end(now);
        true
    }

    pub fn on_state(&mut self, now: Instant, peer: &str, id: u32, state: AlertState) -> Vec<Out> {
        use AlertState::*;
        if !matches!(state, Sounding | OnScreen | TotalSilence | Silenced | OnMyWay | Finished | Stopped) {
            return Vec::new();
        }
        let Some(o) = self.rings.get_mut(peer).into_iter().chain(self.sos.as_mut()).find(|o| o.id == id) else {
            return Vec::new();
        };
        let Some(p) = o.people.get_mut(peer) else { return Vec::new() };
        p.answered = true;
        if o.ended {
            if state == Stopped {
                p.state = Stopped;
            }
            return Vec::new();
        }
        if p.state == state {
            return Vec::new();
        }
        p.state = state;
        p.since = now;
        vec![Out::State(peer.into(), o.kind, state)]
    }

    // ---- Time -------------------------------------------------------------------

    /// `trusted`: everyone an SOS goes to now.
    pub fn tick(&mut self, now: Instant, trusted: &[String], reach: &dyn Fn(&str) -> Reach) -> Vec<Out> {
        let mut out = Vec::new();
        for a in self.incoming.iter_mut().filter(|a| !a.ended) {
            let ttl = if a.kind == AlertKind::Sos { SOS_TTL } else { RING_TTL };
            if now.saturating_duration_since(a.at) > ttl {
                a.ended = true;
                out.push(a.shown());
            }
        }
        for r in self.rings.values_mut() {
            r.tick(now, reach, &mut out);
        }
        self.rings.retain(|_, r| !r.done(now));
        if let Some(s) = self.sos.as_mut() {
            if !s.ended && now.saturating_duration_since(s.started) > SOS_TTL {
                s.end(now);
                out.push(Out::SosOver);
            }
            if !s.ended {
                s.people.retain(|id, _| trusted.contains(id));
                for id in trusted {
                    s.people.entry(id.clone()).or_insert_with(|| Person::new(now));
                }
            }
            s.tick(now, reach, &mut out);
        }
        if self.sos.as_ref().is_some_and(|s| s.done(now)) {
            self.sos = None;
        }
        out
    }

    /// When to look again; none = nothing is going on.
    pub fn pause(&self) -> Option<Duration> {
        let busy = |o: &Outgoing| o.people.values().any(|p| p.present && (p.owed > 0 || p.updates > 0));
        if !self.rings.is_empty() || self.sos.as_ref().is_some_and(|s| busy(s) || s.people.is_empty()) {
            Some(Duration::from_secs(1))
        } else if self.sos.is_some() {
            Some(Duration::from_secs(5))
        } else if self.incoming.iter().any(|a| !a.ended) {
            Some(Duration::from_secs(30))
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Sounds
// ---------------------------------------------------------------------------

const RATE: u32 = 22_050;
const WAV_HEADER: usize = 44;

/// One cycle of the alert's sound, to be played in a loop: a 16-bit mono WAV file. Made here so
/// that every app sounds the same. Both stay around 1–3 kHz, where small speakers are loudest and
/// ears most sensitive.
pub fn alert_sound(kind: AlertKind) -> Vec<u8> {
    let samples = match kind {
        AlertKind::Ring => chirps(),
        AlertKind::Sos => siren(),
    };
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(WAV_HEADER + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// A tone whose pitch follows `hz` (given the position, 0–1), fading at both ends so that
/// nothing clicks. Squeezed towards a square wave, which is louder at the same peak.
fn tone(out: &mut Vec<i16>, ms: u32, hz: impl Fn(f32) -> f32) {
    let n = (RATE * ms / 1000) as usize;
    let fade = (RATE / 200) as f32; // 5 ms
    let mut phase = 0.0f32;
    for i in 0..n {
        phase = (phase + hz(i as f32 / n as f32) / RATE as f32).fract();
        let edge = (i.min(n - 1 - i) as f32 / fade).min(1.0);
        let wave = (2.5 * (TAU * phase).sin()).tanh();
        out.push((wave * edge * 0.95 * f32::from(i16::MAX)) as i16);
    }
}

fn silence(out: &mut Vec<i16>, ms: u32) {
    out.resize(out.len() + (RATE * ms / 1000) as usize, 0);
}

/// Four quick two-note chirps, then a pause to listen for where they come from.
fn chirps() -> Vec<i16> {
    let mut out = Vec::new();
    for _ in 0..4 {
        tone(&mut out, 90, |_| 2100.0);
        tone(&mut out, 90, |_| 2800.0);
        silence(&mut out, 60);
    }
    silence(&mut out, 540);
    out
}

/// Two slow rises and falls.
fn siren() -> Vec<i16> {
    let mut out = Vec::new();
    for _ in 0..2 {
        tone(&mut out, 1000, |t| 900.0 + 1900.0 * (1.0 - (2.0 * t - 1.0).abs()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &dyn Fn(&str) -> Reach = &|_| Reach::Good;
    const AWAY: &dyn Fn(&str) -> Reach = &|_| Reach::Away;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }
    fn sends(out: &[Out]) -> usize {
        out.iter().filter(|o| matches!(o, Out::Send(..))).count()
    }
    fn shown(out: &[Out]) -> Vec<bool> {
        out.iter().filter_map(|o| if let Out::Incoming(a) = o { Some(a.active) } else { None }).collect()
    }
    fn start(id: u32, kind: AlertKind) -> (u32, AlertKind, u64, Option<SharedLocation>) {
        (id, kind, 0, None)
    }
    /// Every state `peer` went through, and how many messages it was sent, over `n` seconds.
    fn run(a: &mut Alerts, from: Instant, n: u64, trusted: &[String], reach: &dyn Fn(&str) -> Reach) -> (Vec<AlertState>, usize) {
        let (mut states, mut sent) = (Vec::new(), 0);
        for i in 0..n {
            let out = a.tick(from + secs(i), trusted, reach);
            sent += sends(&out);
            states.extend(out.iter().filter_map(|o| if let Out::State(_, _, s) = o { Some(*s) } else { None }));
        }
        (states, sent)
    }

    #[test]
    fn a_repeated_start_sounds_once_and_gets_the_last_answer_again() {
        let (mut a, t) = (Alerts::default(), Instant::now());
        assert_eq!(shown(&a.on_start(t, "p", start(1, AlertKind::Ring), true)), [true]);
        assert!(a.on_start(t, "p", start(1, AlertKind::Ring), true).is_empty(), "nothing to answer yet");
        assert_eq!(sends(&a.report("p", 1, AlertState::Sounding)), 1);
        let again = a.on_start(t + secs(4), "p", start(1, AlertKind::Ring), true);
        assert_eq!(again, [Out::Send("p".into(), AlertOp::State { id: 1, state: AlertState::Sounding })]);
        // A newer location shows, without a new alert.
        let at = Some(SharedLocation { latitude: 3.0, longitude: 101.5, accuracy_m: None });
        let moved = a.on_start(t + secs(5), "p", (1, AlertKind::Ring, 0, at), true);
        assert!(matches!(&moved[0], Out::Incoming(l) if l.location == at && l.active));
        // Called off; a late repeat doesn't start it again.
        assert_eq!(shown(&a.on_stop("p", 1)), [false]);
        assert!(shown(&a.on_start(t + secs(60), "p", start(1, AlertKind::Ring), true)).is_empty());
        assert!(a.active_incoming().is_empty());
    }

    #[test]
    fn new_alerts_need_a_gap_and_replace_the_old_one() {
        let (mut a, t) = (Alerts::default(), Instant::now());
        a.on_start(t, "p", start(1, AlertKind::Ring), true);
        assert!(a.on_start(t + secs(14), "p", start(2, AlertKind::Ring), true).is_empty());
        assert_eq!(shown(&a.on_start(t + secs(14), "p", start(3, AlertKind::Sos), true)), [true], "an SOS always gets through");
        assert_eq!(shown(&a.on_start(t + secs(14), "q", start(2, AlertKind::Ring), true)), [true], "someone else");
        assert_eq!(shown(&a.on_start(t + secs(16), "p", start(2, AlertKind::Ring), true)), [false, true]);
        for i in 0..200 {
            a.on_start(t + secs(20 + i * 20), "p", start(100 + i as u32, AlertKind::Sos), true);
        }
        assert!(a.incoming.len() <= MAX_INCOMING);
    }

    #[test]
    fn a_persons_answer_outlasts_the_sound() {
        let (mut a, t) = (Alerts::default(), Instant::now());
        a.on_start(t, "p", start(1, AlertKind::Sos), true);
        a.report("p", 1, AlertState::Sounding);
        a.report("p", 1, AlertState::Silenced);
        assert!(a.report("p", 1, AlertState::Finished).is_empty());
        assert_eq!(sends(&a.report("p", 1, AlertState::OnMyWay)), 1);
        assert!(a.report("p", 1, AlertState::Silenced).is_empty());
        assert!(a.report("p", 1, AlertState::Waiting).is_empty() && a.report("p", 9, AlertState::Silenced).is_empty());
        assert_eq!(shown(&a.end_from("p")), [false], "no longer trusted");
    }

    #[test]
    fn a_ring_tries_three_times_then_gives_up_and_never_waits_for_later() {
        let (mut a, t) = (Alerts::default(), Instant::now());
        a.ring(t, 0, 7, "p");
        assert_eq!(run(&mut a, t, 60, &[], GOOD), (vec![AlertState::NoAnswer], 3));
        let mut a = Alerts::default();
        a.ring(t, 0, 7, "p");
        assert_eq!(run(&mut a, t, 60, &[], AWAY), (vec![AlertState::NoAnswer], 0));
        assert_eq!(run(&mut a, t + secs(60), 60, &[], GOOD).1, 0, "not rung once it comes back");
    }

    #[test]
    fn a_ring_is_answered_stopped_and_kept_apart_from_the_next() {
        let (mut a, t) = (Alerts::default(), Instant::now());
        a.ring(t, 0, 7, "p");
        assert_eq!(run(&mut a, t, 1, &[], GOOD).1, 1);
        assert!(a.on_state(t, "q", 7, AlertState::Sounding).is_empty(), "not from them");
        assert_eq!(a.on_state(t, "p", 7, AlertState::Sounding).len(), 1);
        assert_eq!(run(&mut a, t + secs(1), 20, &[], GOOD), (vec![], 0));
        a.stop_ring(t + secs(21), "p");
        assert_eq!(run(&mut a, t + secs(21), 1, &[], GOOD).1, 1);
        a.on_state(t, "p", 7, AlertState::Stopped);
        assert_eq!(run(&mut a, t + secs(22), 30, &[], GOOD).1, 0);
        assert!(a.pause().is_none(), "nothing left to do");
        // Straight after another, the next one waits until the other side would take it.
        a.ring(t + secs(60), 0, 8, "p");
        a.ring(t + secs(61), 0, 9, "p");
        assert_eq!(run(&mut a, t + secs(61), 10, &[], GOOD).1, 0);
        assert!(run(&mut a, t + secs(71), 20, &[], GOOD).1 > 0);
        // No word after the sound should have ended.
        let mut a = Alerts::default();
        a.ring(t, 0, 7, "p");
        run(&mut a, t, 1, &[], GOOD);
        a.on_state(t, "p", 7, AlertState::Sounding);
        assert_eq!(run(&mut a, t, 100, &[], GOOD).0, [AlertState::Finished]);
    }

    #[test]
    fn an_sos_reaches_late_comers_and_ends_everywhere() {
        let (mut a, t) = (Alerts::default(), Instant::now());
        let people = ["near".to_string(), "old".into(), "late".into()];
        a.start_sos(t, 0, 5, None);
        let early = |p: &str| match p {
            "near" => Reach::Good,
            "old" => Reach::Old,
            _ => Reach::Away,
        };
        assert_eq!(run(&mut a, t, 1, &people, &early), (vec![AlertState::MessageOnly], 1));
        a.on_state(t, "near", 5, AlertState::Sounding);
        a.on_state(t, "near", 5, AlertState::OnMyWay);
        assert_eq!(run(&mut a, t + secs(1), 600, &people, &early).1, 0);
        let later = |p: &str| if p == "old" { Reach::Old } else { Reach::Good };
        assert_eq!(run(&mut a, t + secs(601), 1, &people, &later).1, 1, "the one who came into range");
        a.on_state(t + secs(602), "late", 5, AlertState::Sounding);
        assert!(a.set_sos_location(SharedLocation { latitude: 1.0, longitude: 2.0, accuracy_m: Some(9) }));
        assert_eq!(run(&mut a, t + secs(610), 30, &people, &later).1, 4, "twice to both");
        assert!(a.end_sos(t + secs(640)) && a.sos().is_none() && !a.end_sos(t + secs(640)));
        a.on_state(t + secs(641), "near", 5, AlertState::Stopped);
        // The other one is away now; it is told when it returns.
        assert_eq!(run(&mut a, t + secs(641), 100, &people, AWAY).1, 0);
        assert!(run(&mut a, t + secs(741), 2, &people, &later).1 >= 1);
        a.on_state(t + secs(743), "late", 5, AlertState::Stopped);
        a.tick(t + secs(744), &people, &later);
        assert!(a.pause().is_none());
    }

    #[test]
    fn an_sos_runs_out_after_two_hours() {
        let (mut a, t) = (Alerts::default(), Instant::now());
        a.start_sos(t, 0, 5, None);
        a.on_start(t, "q", start(1, AlertKind::Sos), true);
        assert!(!a.tick(t + SOS_TTL, &[], AWAY).contains(&Out::SosOver));
        let out = a.tick(t + SOS_TTL + secs(1), &[], AWAY);
        assert!(out.contains(&Out::SosOver) && shown(&out) == [false]);
        assert!(a.sos().is_none());
    }

    #[test]
    fn sounds_are_loud_wav_files_that_loop_without_a_click() {
        for (kind, ms) in [(AlertKind::Ring, 1500), (AlertKind::Sos, 2000)] {
            let wav = alert_sound(kind);
            assert_eq!(&wav[..4], b"RIFF");
            assert_eq!(&wav[8..12], b"WAVE");
            assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize, wav.len() - 8);
            let pcm: Vec<i16> = wav[WAV_HEADER..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            let expected = (RATE * ms / 1000) as usize;
            assert!(pcm.len().abs_diff(expected) < 20, "{kind:?} {}", pcm.len());
            assert!(pcm.iter().any(|s| s.unsigned_abs() > 30_000));
            assert!(pcm[0].unsigned_abs() < 500 && pcm[pcm.len() - 1].unsigned_abs() < 500);
        }
    }
}
