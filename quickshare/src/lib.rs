//! Quick Share (once Nearby Share): sends files to, and receives them from, any nearby device
//! that has it. It knows nothing of TerraLink's mesh, peers or messages, on purpose: this crate
//! doesn't depend on the core, so it can't.
//!
//! Sources: the message definitions of google/nearby and the key exchange of google/ukey2 (both
//! Apache-2.0), and NearDrop's description of the protocol (public domain). See NOTICE.md.

mod ble;
mod conn;
mod endpoint;
mod error;
mod files;
mod gatt;
mod hub;
#[cfg(feature = "mdns")]
mod mdns;
mod network;
mod proto;
mod qr;
mod receive;
mod secure;
mod send;
mod text;
mod ukey;
mod wire;

pub use ble::{advert_version, BleAdvert, BLE_SERVICE};
pub use endpoint::{clean_label, endpoint_id_of, DeviceType, EndpointInfo, Os, Profile, SERVICE_TYPE, TXT_KEY};
pub use error::{Error, Result};
pub use gatt::{Gatt, SendPacket, GATT_ADVERT, GATT_INDICATE, GATT_SMALL, GATT_WRITE};
pub use files::{clean_name, Folder, Sink, Storage};
pub use hub::{is_sending, Announcement, ByBluetooth, Hub, Nearby, NearbyBluetooth};
#[cfg(feature = "mdns")]
pub use mdns::{Announcer, Browser, Found};
pub use network::{Network, WifiNetwork};
pub use qr::{qr_squares, QrKey};
pub use receive::Receiver;
pub use send::{mime_of, send, Content, OutFile, Sending};
pub use text::{TextInfo, MAX_TEXT_BYTES};
pub use wire::{Closer, Link, LinkRead};

use std::{
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
    time::{Duration, Instant},
};

/// Whether files of this size in total move to a Wi-Fi network of the devices' own, if they share
/// none. Smaller ones stay on Bluetooth.
pub fn moves_to_wifi(total: u64) -> bool {
    total > network::SMALL
}

/// The largest file accepted or sent.
pub const MAX_FILE_BYTES: u64 = 4 << 30;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Receiving: someone wants to send these files, or this text. Reply with `Receiver::answer`.
    /// `moves`: the devices change to a Wi-Fi network of their own once this is accepted.
    Request {
        device: Option<String>,
        kind: DeviceType,
        code: String,
        files: Vec<FileInfo>,
        text: Option<TextInfo>,
        total: u64,
        moves: bool,
    },
    /// Sending: connected; the other person is being asked. Both screens show this code.
    Code(String),
    Accepted,
    /// At most 4 a second.
    Progress { done: u64, total: u64, bytes_per_sec: u64 },
    /// Receiving: one file is complete.
    FileSaved { name: String, place: String },
    /// Receiving: the text. It is kept nowhere else.
    Text(String),
    Finished,
    Failed(Error),
}

/// Called from this crate's own threads; return quickly.
pub trait Events: Send + Sync {
    fn event(&self, id: u64, event: Event);

    /// Progress and failures of connections too early to show anyone, for a log.
    fn debug(&self, _id: u64, _step: &str) {}
}

/// What the person at this device wants of a running transfer.
#[derive(Default)]
pub(crate) struct Control {
    cancel: AtomicBool,
    answer: AtomicU8,
}

impl Control {
    fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Lets the goodbye itself go out.
    fn clear_cancel(&self) {
        self.cancel.store(false, Ordering::Relaxed);
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn answer(&self, accept: bool) {
        self.answer.store(if accept { 1 } else { 2 }, Ordering::Relaxed);
    }

    fn answered(&self) -> Option<bool> {
        match self.answer.load(Ordering::Relaxed) {
            0 => None,
            a => Some(a == 1),
        }
    }
}

/// Turns chunks into progress events with a steady speed.
pub(crate) struct Meter {
    total: u64,
    done: u64,
    shown: Instant,
    /// Where the speed is measured from; moves along every few seconds.
    from: (Instant, u64),
    prev: (Instant, u64),
    speed: u64,
}

impl Meter {
    const EVERY: Duration = Duration::from_millis(250);

    fn new(total: u64) -> Self {
        let now = Instant::now();
        Self { total, done: 0, shown: now, from: (now, 0), prev: (now, 0), speed: 0 }
    }

    fn add(&mut self, n: usize) -> Option<Event> {
        self.done = self.done.saturating_add(n as u64);
        let now = Instant::now();
        if now.duration_since(self.shown) < Self::EVERY {
            return None;
        }
        self.shown = now;
        let ms = now.duration_since(self.from.0).as_millis().max(1);
        self.speed = u64::try_from(u128::from(self.done - self.from.1) * 1000 / ms).unwrap_or(0);
        if now.duration_since(self.prev.0) > Duration::from_secs(2) {
            self.from = self.prev;
            self.prev = (now, self.done);
        }
        Some(self.last())
    }

    fn last(&self) -> Event {
        Event::Progress { done: self.done, total: self.total, bytes_per_sec: self.speed }
    }
}

#[cfg(test)]
mod tests;
