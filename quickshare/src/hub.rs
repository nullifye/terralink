//! What every app does the same way: one transfer at a time, whether sent or received, one QR
//! code at a time, and ids that are never used twice. The apps add the screen and, except on
//! Windows, the discovery.

use crate::{
    endpoint_id_of, qr_squares, send, DeviceType, EndpointInfo, Error, Event, Events, Os, OutFile, Profile, QrKey,
    Receiver, Result, Sending, Storage,
};
use std::{
    net::ToSocketAddrs,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    thread,
    time::{Duration, Instant},
};

/// A device that can be sent to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nearby {
    pub id: String,
    pub name: String,
    pub kind: DeviceType,
    /// It scanned our code: send to it without asking further.
    pub scanned: bool,
}

/// What to announce by mDNS while receiving is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Announcement {
    pub service_name: String,
    /// The value of the TXT record `TXT_KEY`.
    pub txt: String,
    pub port: u16,
}

pub struct Hub {
    device: DeviceType,
    os: Os,
    events: Arc<dyn Events>,
    busy: Arc<AtomicBool>,
    /// Each receiver and each sending gets its own block of 2^32 ids.
    blocks: AtomicU64,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    receiver: Option<Receiving>,
    sending: Option<(u64, Sending)>,
    qr: Option<Arc<QrKey>>,
}

struct Receiving {
    block: u64,
    receiver: Receiver,
    endpoint_id: String,
}

const BLOCK: u32 = 32;

/// Whether a transfer's id, from a `Hub`, belongs to files sent from this device. Received ones
/// count up from 1 within their block.
pub fn is_sending(id: u64) -> bool {
    id.trailing_zeros() >= BLOCK
}

impl Hub {
    pub fn new(device: DeviceType, os: Os, events: Arc<dyn Events>) -> Self {
        Self {
            device,
            os,
            events,
            busy: Arc::default(),
            blocks: AtomicU64::new(1),
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn numbered(&self, frees: bool) -> (u64, Arc<Numbered>) {
        let block = self.blocks.fetch_add(1, Ordering::Relaxed) << BLOCK;
        let busy = frees.then(|| self.busy.clone());
        (block, Arc::new(Numbered { block, busy, events: self.events.clone() }))
    }

    /// Switches receiving on, or restarts it under a new name.
    pub fn start_receiving(&self, name: &str, storage: Arc<dyn Storage>) -> Result<Announcement> {
        let profile = Profile::new(name, self.device, self.os)?;
        let endpoint_id = profile.endpoint_id_str();
        let (block, events) = self.numbered(false);
        let receiver = Receiver::start_sharing(profile, storage, events, self.busy.clone())?;
        let (service_name, txt) = receiver.announcement();
        let port = receiver.port();
        self.state().receiver = Some(Receiving { block, receiver, endpoint_id });
        Ok(Announcement { service_name, txt, port })
    }

    /// Also ends a transfer that is being received.
    pub fn stop_receiving(&self) {
        self.state().receiver = None;
    }

    /// For when the app quits. Waits a moment for a running transfer to tell the other device and
    /// to delete its unfinished file.
    pub fn shut_down(&self) {
        self.stop_receiving();
        if let Some((_, s)) = self.state().sending.take() {
            s.cancel();
        }
        let until = Instant::now() + Duration::from_secs(2);
        while self.busy.load(Ordering::Acquire) && Instant::now() < until {
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn answer(&self, id: u64, accept: bool) {
        if let Some(r) = self.state().receiver.as_ref().filter(|r| id > r.block) {
            r.receiver.answer(id - r.block, accept);
        }
    }

    pub fn cancel(&self, id: u64) {
        let state = self.state();
        if let Some((_, s)) = state.sending.as_ref().filter(|(i, _)| *i == id) {
            s.cancel();
        } else if let Some(r) = state.receiver.as_ref().filter(|r| id > r.block) {
            r.receiver.cancel(id - r.block);
        }
    }

    /// A new code for the next sending, as rows of squares (true is dark). Replaces the last one.
    pub fn new_code(&self) -> Result<Vec<Vec<bool>>> {
        let key = QrKey::new()?;
        let squares = qr_squares(&key.url())?;
        self.state().qr = Some(Arc::new(key));
        Ok(squares)
    }

    pub fn forget_code(&self) {
        self.state().qr = None;
    }

    /// Reads a discovered service. None if it isn't a device to show: this one, or a hidden one.
    pub fn nearby(&self, service_name: &str, txt: &str) -> Option<Nearby> {
        let id = endpoint_id_of(service_name)?;
        let info = EndpointInfo::parse_txt(txt)?;
        let state = self.state();
        if state.receiver.as_ref().is_some_and(|r| r.endpoint_id == id) {
            return None;
        }
        let scanned = state.qr.as_ref().and_then(|q| q.matches(&info));
        let name = scanned.clone().or(info.name)?;
        let name = if name.is_empty() { "Unnamed device".into() } else { name };
        Some(Nearby { id, name, kind: info.device, scanned: scanned.is_some() })
    }

    /// Sends to the first address that answers. `to` holds "host:port", looked up in the
    /// background. `scanned` is from `Nearby`. Returns the id that comes with the events.
    pub fn send(&self, name: &str, to: Vec<String>, files: Vec<OutFile>, scanned: bool) -> Result<u64> {
        let profile = Profile::new(name, self.device, self.os)?;
        let mut state = self.state();
        if self.busy.swap(true, Ordering::AcqRel) {
            return Err(Error::Busy);
        }
        let (block, events) = self.numbered(true);
        let qr = state.qr.clone().filter(|_| scanned);
        let find = move || to.iter().filter_map(|a| a.to_socket_addrs().ok()).flatten().collect();
        match send(block, find, profile, files, qr, events) {
            Ok(s) => {
                state.sending = Some((block, s));
                Ok(block)
            }
            Err(e) => {
                self.busy.store(false, Ordering::Release);
                Err(e)
            }
        }
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        if let Some((_, s)) = self.state().sending.take() {
            s.cancel();
        }
    }
}

/// Moves a receiver's own ids (1, 2, …) into its block. A sending uses the block's number itself.
struct Numbered {
    block: u64,
    /// Set for a sending, which is over with its last event.
    busy: Option<Arc<AtomicBool>>,
    events: Arc<dyn Events>,
}

impl Events for Numbered {
    fn event(&self, id: u64, event: Event) {
        if let (Some(busy), Event::Finished | Event::Failed(_)) = (&self.busy, &event) {
            // First, so that the next transfer can start as soon as this one is seen to end.
            busy.store(false, Ordering::Release);
        }
        self.events.event(self.block | id, event);
    }

    fn debug(&self, id: u64, step: &str) {
        self.events.debug(self.block | id, step);
    }
}
