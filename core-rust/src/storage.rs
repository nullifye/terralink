//! SQLite (WAL) chat persistence with a hard 1 MiB page cache and an outbox for
//! store-and-forward delivery of direct messages.

use crate::{
    carry, CallMode, CallOutcome, CallRecord, ChatMessage, DeliveryStatus, GroupReceipts, SavedPeerRecord, SoundMode, TerraLinkError, VoiceInfo,
};
use rusqlite::{params, Connection};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Mutex,
};

pub struct MessageStore {
    conn: Mutex<Connection>,
}

/// Per-peer conversation counts for the peer info screen.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PeerStats {
    pub first_contact: Option<u64>,
    pub sent: u32,
    pub received: u32,
    pub calls: u32,
}

pub struct OutboxItem {
    pub message_id: String,
    pub recipient_id: String,
    pub sender_name: String,
    pub text: String,
    pub timestamp: u64,
    pub attempts: u32,
    pub last_attempt: u64,
    /// When it (last) entered the queue: sent, or put back after failing. Expiry counts from here.
    pub queued_at: u64,
    /// A voice message: its clip goes in parts (see `voice_clip`).
    pub voice: bool,
    /// A device holds it in its mailbox for the recipient.
    pub held: bool,
}

/// How an incoming message reached this device, for its info view.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Arrival {
    /// "Wi-Fi", "Bluetooth" or "LoRa": the link it came in on.
    pub link: String,
    /// The neighbour it came from (its name), when it was relayed.
    pub via: Option<String>,
    /// Signal strength of that link when it arrived (Bluetooth or LoRa), dBm.
    pub rssi: Option<i16>,
    /// Handed over by a device that held it in its mailbox.
    pub from_mailbox: bool,
}

/// What the info view of one message shows (times in epoch seconds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoRow {
    pub sent_at: u64,
    pub received_at: Option<u64>,
    pub delivered_at: Option<u64>,
    pub read_at: Option<u64>,
    pub hops: u8,
    pub is_outgoing: bool,
    pub status: DeliveryStatus,
    pub attempts: u32,
    pub arrival: Arrival,
    pub holders: u32,
}

/// One piece of mail kept for someone else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldMail {
    pub mail_id: String,
    pub sealed: Vec<u8>,
}

/// What a device answered when asked to keep a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deposit {
    Waiting,
    Held,
    Refused,
}

/// A carried message as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarriedRow {
    pub id: carry::Id,
    pub src: String,
    /// None for an emergency broadcast.
    pub group_id: Option<String>,
    /// None: only remember it.
    pub body: Option<Vec<u8>>,
    pub expires: u64,
    /// Shown here already, or not for this device.
    pub delivered: bool,
}

/// Limits on the mail this device keeps for others.
pub const MAIL_ITEM_BYTES: usize = 20 * 1024;
pub const MAIL_TOTAL_BYTES: i64 = 8 * 1024 * 1024;
pub const MAIL_PER_SENDER: i64 = 100;
pub const MAIL_PER_SENDER_BYTES: i64 = 1024 * 1024;
pub const MAIL_PER_RECIPIENT: i64 = 200;

fn status_to_i64(s: DeliveryStatus) -> i64 {
    match s {
        DeliveryStatus::Pending => 0,
        DeliveryStatus::Sent => 1,
        DeliveryStatus::Delivered => 2,
        DeliveryStatus::Failed => 3,
        DeliveryStatus::Read => 4,
        DeliveryStatus::Held => 5,
    }
}

fn status_from_i64(v: i64) -> DeliveryStatus {
    match v {
        0 => DeliveryStatus::Pending,
        2 => DeliveryStatus::Delivered,
        3 => DeliveryStatus::Failed,
        4 => DeliveryStatus::Read,
        5 => DeliveryStatus::Held,
        _ => DeliveryStatus::Sent,
    }
}

const CARRIED_COLS: &str = "SELECT id, src, group_id, body, expires, delivered FROM carried";

fn row_to_carried(r: &rusqlite::Row<'_>) -> rusqlite::Result<CarriedRow> {
    let id: Vec<u8> = r.get(0)?;
    Ok(CarriedRow {
        id: id.try_into().map_err(|_| rusqlite::Error::InvalidQuery)?,
        src: r.get(1)?,
        group_id: r.get(2)?,
        body: r.get(3)?,
        expires: r.get::<_, i64>(4)? as u64,
        delivered: r.get::<_, i64>(5)? != 0,
    })
}

const SELECT_COLS: &str = "message_id, sender_id, sender_name, recipient_id, text, timestamp_epoch, hops, \
     is_outgoing, status, call_mode, call_outcome, call_secs, is_request, group_id, \
     (SELECT duration_ms FROM voice_clips v WHERE v.message_id = messages.message_id), \
     (SELECT waveform FROM voice_clips v WHERE v.message_id = messages.message_id), \
     (SELECT COUNT(*) FROM group_receipts g WHERE g.message_id = messages.message_id), \
     (SELECT COUNT(delivered_at) FROM group_receipts g WHERE g.message_id = messages.message_id), \
     (SELECT COUNT(read_at) FROM group_receipts g WHERE g.message_id = messages.message_id)";

/// Receipts for group messages wait this long for their sender to come into reach.
const GROUP_OWED_SECS: u64 = 7 * 24 * 3600;
/// Sent ones are kept this long, to go again if the sender turns out to have lost its keys.
const GROUP_SENT_SECS: u64 = 30;

/// The statuses a message may move to `status` from: forward only (Pending → Sent → Held →
/// Delivered → Read), and a delivered message never fails.
fn allowed_from(status: DeliveryStatus) -> &'static str {
    match status {
        DeliveryStatus::Pending => "()",
        DeliveryStatus::Sent => "(0)",
        DeliveryStatus::Held => "(0, 1)",
        DeliveryStatus::Delivered => "(0, 1, 5)",
        DeliveryStatus::Read => "(0, 1, 2, 5)",
        DeliveryStatus::Failed => "(0, 1, 5)",
    }
}

fn mode_to_i64(m: CallMode) -> i64 {
    match m {
        CallMode::FullDuplex => 0,
        CallMode::PushToTalk => 1,
    }
}

fn outcome_to_i64(o: CallOutcome) -> i64 {
    match o {
        CallOutcome::Completed => 0,
        CallOutcome::Declined => 1,
        CallOutcome::Missed => 2,
        CallOutcome::Cancelled => 3,
        CallOutcome::NoAnswer => 4,
        CallOutcome::Failed => 5,
    }
}

fn outcome_from_i64(v: i64) -> CallOutcome {
    match v {
        0 => CallOutcome::Completed,
        1 => CallOutcome::Declined,
        2 => CallOutcome::Missed,
        3 => CallOutcome::Cancelled,
        4 => CallOutcome::NoAnswer,
        _ => CallOutcome::Failed,
    }
}

impl MessageStore {
    pub fn open(storage_dir: &str) -> Result<Self, TerraLinkError> {
        let conn = Connection::open(Path::new(storage_dir).join("terralink.db"))
            .map_err(|_| TerraLinkError::StorageFailure)?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::init(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn init(conn: Connection) -> Result<Self, TerraLinkError> {
        let err = |_| TerraLinkError::StorageFailure;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA cache_size = -1024;
            PRAGMA temp_store = FILE;
            PRAGMA mmap_size = 0;

            CREATE TABLE IF NOT EXISTS messages (
                message_id      TEXT PRIMARY KEY,
                sender_id       TEXT NOT NULL,
                sender_name     TEXT NOT NULL,
                recipient_id    TEXT,
                text            TEXT NOT NULL,
                timestamp_epoch INTEGER NOT NULL,
                hops            INTEGER NOT NULL,
                is_outgoing     INTEGER NOT NULL
            );
            ",
        )
        .map_err(err)?;

        // v2 migration: delivery status & outbox bookkeeping.
        let has_status: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('messages') WHERE name = 'status'")
            .and_then(|mut s| s.exists([]))
            .map_err(err)?;
        if !has_status {
            conn.execute_batch(
                "
                ALTER TABLE messages ADD COLUMN status INTEGER NOT NULL DEFAULT 1;
                ALTER TABLE messages ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE messages ADD COLUMN last_attempt INTEGER NOT NULL DEFAULT 0;
                ",
            )
            .map_err(err)?;
        }
        // v3 migration: call-history entries.
        let has_call: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('messages') WHERE name = 'call_outcome'")
            .and_then(|mut s| s.exists([]))
            .map_err(err)?;
        if !has_call {
            conn.execute_batch(
                "
                ALTER TABLE messages ADD COLUMN call_mode INTEGER;
                ALTER TABLE messages ADD COLUMN call_outcome INTEGER;
                ALTER TABLE messages ADD COLUMN call_secs INTEGER;
                ",
            )
            .map_err(err)?;
        }
        // v5 migration: message requests (direct messages from untrusted peers in trusted-only mode).
        let has_request: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('messages') WHERE name = 'is_request'")
            .and_then(|mut s| s.exists([]))
            .map_err(err)?;
        if !has_request {
            conn.execute_batch("ALTER TABLE messages ADD COLUMN is_request INTEGER NOT NULL DEFAULT 0;")
                .map_err(err)?;
        }
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS known_peers (
                peer_id          TEXT PRIMARY KEY,
                display_name     TEXT NOT NULL,
                last_ip          TEXT NOT NULL,
                last_port        INTEGER NOT NULL,
                first_seen       INTEGER NOT NULL,
                last_seen        INTEGER NOT NULL,
                connection_count INTEGER NOT NULL DEFAULT 1,
                is_trusted       INTEGER NOT NULL DEFAULT 0,
                is_blocked       INTEGER NOT NULL DEFAULT 0,
                has_request      INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_known_peers_last_seen
                ON known_peers (last_seen DESC);
            CREATE TABLE IF NOT EXISTS settings (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS pinned_sites (
                address TEXT NOT NULL,
                port    INTEGER NOT NULL,
                label   TEXT NOT NULL,
                PRIMARY KEY (address, port)
            );
            CREATE TABLE IF NOT EXISTS peer_keys (
                peer_id     TEXT PRIMARY KEY,
                ed25519_pub BLOB NOT NULL,
                verified    INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_messages_peer_time
                ON messages (recipient_id, timestamp_epoch DESC);
            CREATE INDEX IF NOT EXISTS idx_messages_sender_time
                ON messages (sender_id, timestamp_epoch DESC);
            CREATE INDEX IF NOT EXISTS idx_messages_outbox
                ON messages (status) WHERE is_outgoing = 1 AND status IN (0, 1);
            ",
        )
        .map_err(err)?;

        // v8 migration: whether an incoming message was seen (0 no, 1 yes, 2 yes and its read
        // receipt is still to be sent). Messages from before count as seen.
        let has_seen: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('messages') WHERE name = 'seen'")
            .and_then(|mut s| s.exists([]))
            .map_err(err)?;
        if !has_seen {
            conn.execute_batch("ALTER TABLE messages ADD COLUMN seen INTEGER NOT NULL DEFAULT 1;")
                .map_err(err)?;
        }
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_messages_unseen ON messages (sender_id) WHERE is_outgoing = 0 AND seen != 1;",
        )
        .map_err(err)?;
        // v7 migration: when a failed message was put back in the queue (its 24 h start again).
        let has_retried: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('messages') WHERE name = 'retried_at'")
            .and_then(|mut s| s.exists([]))
            .map_err(err)?;
        if !has_retried {
            conn.execute_batch("ALTER TABLE messages ADD COLUMN retried_at INTEGER NOT NULL DEFAULT 0;")
                .map_err(err)?;
        }
        // v9 migration (0.7.0): group chats. A group message has no recipient and a group id.
        let has_group: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('messages') WHERE name = 'group_id'")
            .and_then(|mut s| s.exists([]))
            .map_err(err)?;
        if !has_group {
            conn.execute_batch("ALTER TABLE messages ADD COLUMN group_id TEXT;").map_err(err)?;
        }
        conn.execute_batch(
            "
            CREATE INDEX IF NOT EXISTS idx_messages_group_time
                ON messages (group_id, timestamp_epoch DESC) WHERE group_id IS NOT NULL;
            CREATE TABLE IF NOT EXISTS groups (
                group_id   TEXT PRIMARY KEY,
                name       TEXT NOT NULL,
                admin      TEXT NOT NULL,
                epoch      INTEGER NOT NULL,
                version    INTEGER NOT NULL DEFAULT 1,
                key        BLOB NOT NULL,
                prev_epoch INTEGER,
                prev_key   BLOB,
                rotated_at INTEGER NOT NULL DEFAULT 0,
                created    INTEGER NOT NULL,
                left_group INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS group_members (
                group_id    TEXT NOT NULL,
                peer_id     TEXT NOT NULL,
                name        TEXT NOT NULL,
                acked_epoch INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (group_id, peer_id)
            );
            -- Who still has to hear that this device left, or that they were removed.
            CREATE TABLE IF NOT EXISTS group_notices (
                group_id TEXT NOT NULL,
                peer_id  TEXT NOT NULL,
                removed  INTEGER NOT NULL,
                epoch    INTEGER NOT NULL,
                pending  INTEGER NOT NULL,
                PRIMARY KEY (group_id, peer_id)
            );
            ",
        )
        .map_err(err)?;
        // v10 migration (0.8.0): message info, voice messages, the mailbox, profile icons.
        let has_received: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('messages') WHERE name = 'received_at'")
            .and_then(|mut s| s.exists([]))
            .map_err(err)?;
        if !has_received {
            conn.execute_batch(
                "
                ALTER TABLE messages ADD COLUMN received_at INTEGER;
                ALTER TABLE messages ADD COLUMN delivered_at INTEGER;
                ALTER TABLE messages ADD COLUMN read_at INTEGER;
                ALTER TABLE messages ADD COLUMN arrival_link TEXT;
                ALTER TABLE messages ADD COLUMN arrival_via TEXT;
                ALTER TABLE messages ADD COLUMN arrival_rssi INTEGER;
                ALTER TABLE messages ADD COLUMN from_mailbox INTEGER NOT NULL DEFAULT 0;
                ",
            )
            .map_err(err)?;
        }
        let has_avatar: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('known_peers') WHERE name = 'avatar'")
            .and_then(|mut s| s.exists([]))
            .map_err(err)?;
        if !has_avatar {
            conn.execute_batch("ALTER TABLE known_peers ADD COLUMN avatar INTEGER NOT NULL DEFAULT 0;").map_err(err)?;
        }
        conn.execute_batch(
            "
            CREATE INDEX IF NOT EXISTS idx_messages_queue
                ON messages (status) WHERE is_outgoing = 1 AND status IN (0, 1, 5);
            CREATE TABLE IF NOT EXISTS voice_clips (
                message_id  TEXT PRIMARY KEY,
                data        BLOB NOT NULL,
                duration_ms INTEGER NOT NULL,
                waveform    BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS mailbox (
                mail_id   TEXT PRIMARY KEY,
                to_id     TEXT NOT NULL,
                depositor TEXT NOT NULL,
                sealed    BLOB NOT NULL,
                size      INTEGER NOT NULL,
                expires   INTEGER NOT NULL,
                stored_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_mailbox_to ON mailbox (to_id);
            CREATE TABLE IF NOT EXISTS mail_deposits (
                message_id TEXT NOT NULL,
                holder     TEXT NOT NULL,
                held       INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (message_id, holder)
            );
            -- Broadcasts and group messages carried for devices out of reach (see carry.rs). A row
            -- without a body is only remembered, so that it isn't fetched again.
            CREATE TABLE IF NOT EXISTS carried (
                id        BLOB PRIMARY KEY,
                kind      INTEGER NOT NULL,
                src       TEXT NOT NULL,
                group_id  TEXT,
                body      BLOB,
                size      INTEGER NOT NULL,
                expires   INTEGER NOT NULL,
                stored_at INTEGER NOT NULL,
                delivered INTEGER NOT NULL
            );
            -- Earlier group keys, for messages that were on their way when the key changed.
            CREATE TABLE IF NOT EXISTS group_keys (
                group_id TEXT NOT NULL,
                epoch    INTEGER NOT NULL,
                key      BLOB NOT NULL,
                retired  INTEGER NOT NULL,
                PRIMARY KEY (group_id, epoch)
            );
            CREATE TABLE IF NOT EXISTS owed_acks (
                peer_id    TEXT NOT NULL,
                message_id TEXT NOT NULL,
                PRIMARY KEY (peer_id, message_id)
            );
            -- 1.3.0: who has an own group message: a row per member at the time of sending.
            CREATE TABLE IF NOT EXISTS group_receipts (
                message_id   TEXT NOT NULL,
                peer_id      TEXT NOT NULL,
                delivered_at INTEGER,
                read_at      INTEGER,
                PRIMARY KEY (message_id, peer_id)
            );
            -- 1.3.0: receipts this device owes for group messages (read: 0 = delivered, 1 = read;
            -- sent: when it went out, 0 = still waiting).
            CREATE TABLE IF NOT EXISTS group_owed (
                peer_id    TEXT NOT NULL,
                message_id TEXT NOT NULL,
                read       INTEGER NOT NULL,
                since      INTEGER NOT NULL,
                sent       INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (peer_id, message_id)
            );
            ",
        )
        .map_err(err)?;
        // v12 migration (1.3.0): the TerraLink version each known peer was last seen with.
        let has_app: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('known_peers') WHERE name = 'app'")
            .and_then(|mut s| s.exists([]))
            .map_err(err)?;
        if !has_app {
            conn.execute_batch("ALTER TABLE known_peers ADD COLUMN app TEXT NOT NULL DEFAULT '';").map_err(err)?;
        }
        // v11 migration (1.2.0): when a device was asked to keep a message.
        let has_at: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('mail_deposits') WHERE name = 'at'")
            .and_then(|mut s| s.exists([]))
            .map_err(err)?;
        if !has_at {
            conn.execute_batch("ALTER TABLE mail_deposits ADD COLUMN at INTEGER NOT NULL DEFAULT 0;").map_err(err)?;
        }
        // v6 migration: last known battery and ring status of each known peer.
        let has_battery: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('known_peers') WHERE name = 'battery'")
            .and_then(|mut s| s.exists([]))
            .map_err(err)?;
        if !has_battery {
            conn.execute_batch(
                "
                ALTER TABLE known_peers ADD COLUMN battery INTEGER NOT NULL DEFAULT 255;
                ALTER TABLE known_peers ADD COLUMN charging INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE known_peers ADD COLUMN sound INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE known_peers ADD COLUMN volume INTEGER NOT NULL DEFAULT 255;
                ",
            )
            .map_err(err)?;
        }

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Returns true when the message was new.
    pub fn insert_message(&self, msg: &ChatMessage) -> Result<bool, TerraLinkError> {
        self.insert_arrived(msg, None)
    }

    /// Stores a message, and for an incoming one when and how it arrived. A voice message's
    /// clip is stored with it. Returns true when the message was new.
    pub fn insert_arrived(&self, msg: &ChatMessage, arrival: Option<&Arrival>) -> Result<bool, TerraLinkError> {
        self.insert_with_clip(msg, arrival, None)
    }

    /// `insert_arrived` with the clip bytes of a voice message (`msg.voice` set).
    pub fn insert_with_clip(&self, msg: &ChatMessage, arrival: Option<&Arrival>, clip: Option<&[u8]>) -> Result<bool, TerraLinkError> {
        self.insert(msg, arrival, clip, &[])
    }

    /// Stores an own group message, with the members whose receipts count.
    pub fn insert_for_group(&self, msg: &ChatMessage, clip: Option<&[u8]>, members: &[String]) -> Result<bool, TerraLinkError> {
        self.insert(msg, None, clip, members)
    }

    fn insert(
        &self,
        msg: &ChatMessage,
        arrival: Option<&Arrival>,
        clip: Option<&[u8]>,
        members: &[String],
    ) -> Result<bool, TerraLinkError> {
        let mut conn = self.conn.lock().map_err(|_| TerraLinkError::StorageFailure)?;
        let tx = conn.transaction().map_err(|_| TerraLinkError::StorageFailure)?;
        let received = (!msg.is_outgoing).then(|| now_secs() as i64);
        let a = arrival.cloned().unwrap_or_default();
        let n = tx
            .execute(
                "INSERT OR IGNORE INTO messages
                 (message_id, sender_id, sender_name, recipient_id, text, timestamp_epoch, hops, is_outgoing, status,
                  call_mode, call_outcome, call_secs, is_request, seen, group_id,
                  received_at, arrival_link, arrival_via, arrival_rssi, from_mailbox)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
                params![
                    msg.message_id,
                    msg.sender_id,
                    msg.sender_name,
                    msg.recipient_id,
                    msg.text,
                    msg.timestamp_epoch as i64,
                    msg.hops as i64,
                    msg.is_outgoing as i64,
                    status_to_i64(msg.status),
                    msg.call.map(|c| mode_to_i64(c.mode)),
                    msg.call.map(|c| outcome_to_i64(c.outcome)),
                    msg.call.map(|c| c.duration_secs as i64),
                    msg.is_request as i64,
                    !counts_as_unread(msg) as i64,
                    msg.group_id,
                    received,
                    arrival.map(|_| a.link.clone()),
                    a.via,
                    a.rssi.map(i64::from),
                    a.from_mailbox as i64,
                ],
            )
            .map_err(|_| TerraLinkError::StorageFailure)?;
        if n > 0 {
            if let (Some(v), Some(data)) = (&msg.voice, clip) {
                tx.execute(
                    "INSERT OR REPLACE INTO voice_clips (message_id, data, duration_ms, waveform) VALUES (?1, ?2, ?3, ?4)",
                    params![msg.message_id, data, v.duration_ms as i64, v.waveform],
                )
                .map_err(|_| TerraLinkError::StorageFailure)?;
            }
            for m in members {
                tx.execute(
                    "INSERT OR IGNORE INTO group_receipts (message_id, peer_id) VALUES (?1, ?2)",
                    params![msg.message_id, m],
                )
                .map_err(|_| TerraLinkError::StorageFailure)?;
            }
        }
        tx.commit().map_err(|_| TerraLinkError::StorageFailure)?;
        Ok(n > 0)
    }

    /// A voice message's clip bytes.
    pub fn voice_clip(&self, message_id: &str) -> Option<Vec<u8>> {
        use rusqlite::OptionalExtension;
        let conn = self.conn.lock().ok()?;
        conn.query_row("SELECT data FROM voice_clips WHERE message_id = ?1", params![message_id], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    /// One stored message.
    pub fn message(&self, message_id: &str) -> Option<ChatMessage> {
        use rusqlite::OptionalExtension;
        let conn = self.conn.lock().ok()?;
        conn.query_row(
            &format!("SELECT {SELECT_COLS} FROM messages WHERE message_id = ?1"),
            params![message_id],
            row_to_message,
        )
        .optional()
        .ok()
        .flatten()
    }

    /// What the info view of a message shows.
    pub fn message_info(&self, message_id: &str) -> Option<InfoRow> {
        use rusqlite::OptionalExtension;
        let conn = self.conn.lock().ok()?;
        conn.query_row(
            "SELECT timestamp_epoch, received_at, delivered_at, read_at, hops, is_outgoing, status, attempts,
                    arrival_link, arrival_via, arrival_rssi, from_mailbox,
                    (SELECT COUNT(*) FROM mail_deposits d WHERE d.message_id = messages.message_id AND d.held = 1)
             FROM messages WHERE message_id = ?1",
            params![message_id],
            |r| {
                Ok(InfoRow {
                    sent_at: r.get::<_, i64>(0)?.max(0) as u64,
                    received_at: r.get::<_, Option<i64>>(1)?.map(|v| v.max(0) as u64),
                    delivered_at: r.get::<_, Option<i64>>(2)?.map(|v| v.max(0) as u64),
                    read_at: r.get::<_, Option<i64>>(3)?.map(|v| v.max(0) as u64),
                    hops: r.get::<_, i64>(4)?.clamp(0, 255) as u8,
                    is_outgoing: r.get::<_, i64>(5)? != 0,
                    status: status_from_i64(r.get(6)?),
                    attempts: r.get::<_, i64>(7)?.max(0) as u32,
                    arrival: Arrival {
                        link: r.get::<_, Option<String>>(8)?.unwrap_or_default(),
                        via: r.get(9)?,
                        rssi: r.get::<_, Option<i64>>(10)?.map(|v| v.clamp(-200, 50) as i16),
                        from_mailbox: r.get::<_, i64>(11)? != 0,
                    },
                    holders: r.get::<_, i64>(12)?.max(0) as u32,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    // ---- receipts for group messages (1.3.0) -----------------------------------

    /// `peer` has an own group message, or read it. Returns the new counts when that was news,
    /// and None for a repeated receipt or one from someone it wasn't sent to.
    pub fn group_receipt(&self, message_id: &str, peer: &str, read: bool, now: u64) -> Option<GroupReceipts> {
        let conn = self.conn.lock().ok()?;
        let changed = conn
            .execute(
                "UPDATE group_receipts SET
                    delivered_at = COALESCE(delivered_at, ?4),
                    read_at = CASE WHEN ?3 THEN ?4 ELSE read_at END
                 WHERE message_id = ?1 AND peer_id = ?2 AND (delivered_at IS NULL OR (?3 AND read_at IS NULL))",
                params![message_id, peer, read, now as i64],
            )
            .ok()?;
        if changed == 0 {
            return None;
        }
        conn.query_row(
            "SELECT COUNT(*), COUNT(delivered_at), COUNT(read_at) FROM group_receipts WHERE message_id = ?1",
            params![message_id],
            |r| Ok(counts(r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok()
        .flatten()
    }

    /// Each member an own group message was sent to: (id, delivered, read, last known version).
    pub fn group_receipts_of(&self, message_id: &str) -> Vec<(String, Option<u64>, Option<u64>, String)> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut st) = conn.prepare(
            "SELECT g.peer_id, g.delivered_at, g.read_at, COALESCE(k.app, '')
             FROM group_receipts g LEFT JOIN known_peers k ON k.peer_id = g.peer_id WHERE g.message_id = ?1",
        ) else {
            return Vec::new();
        };
        let time = |v: Option<i64>| v.map(|v| v.max(0) as u64);
        st.query_map(params![message_id], |r| Ok((r.get(0)?, time(r.get(1)?), time(r.get(2)?), r.get(3)?)))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// This device owes `peer` a delivery receipt for its group message.
    pub fn owe_group_ack(&self, peer: &str, message_id: &str, now: u64) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "INSERT OR IGNORE INTO group_owed (peer_id, message_id, read, since) VALUES (?1, ?2, 0, ?3)",
                params![peer, message_id, now as i64],
            );
        }
    }

    /// Senders with group receipts waiting for them. Forgets those that waited too long, and
    /// those sent a while ago.
    pub fn group_owed_peers(&self, now: u64) -> Vec<String> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let _ = conn.execute(
            "DELETE FROM group_owed WHERE since <= ?1 OR (sent > 0 AND sent <= ?2)",
            params![now.saturating_sub(GROUP_OWED_SECS) as i64, now.saturating_sub(GROUP_SENT_SECS) as i64],
        );
        let Ok(mut st) = conn.prepare_cached("SELECT DISTINCT peer_id FROM group_owed WHERE sent = 0") else {
            return Vec::new();
        };
        st.query_map([], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    /// Up to `limit` messages of `peer` whose delivery (or read) receipt is waiting.
    pub fn group_owed(&self, peer: &str, read: bool, limit: u32) -> Vec<String> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut st) = conn.prepare_cached(
            "SELECT message_id FROM group_owed WHERE peer_id = ?1 AND read = ?2 AND sent = 0 ORDER BY since, rowid LIMIT ?3",
        ) else {
            return Vec::new();
        };
        st.query_map(params![peer, read, limit], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    /// These receipts went out. One that became a read receipt meanwhile still waits.
    pub fn group_owed_sent(&self, peer: &str, read: bool, ids: &[String], now: u64) {
        if let Ok(conn) = self.conn.lock() {
            for id in ids {
                let _ = conn.execute(
                    "UPDATE group_owed SET sent = ?4 WHERE peer_id = ?1 AND message_id = ?2 AND read = ?3",
                    params![peer, id, read, now as i64],
                );
            }
        }
    }

    /// `peer` couldn't read what was sent to it last: its recent receipts go again.
    pub fn group_owed_again(&self, peer: &str) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute("UPDATE group_owed SET sent = 0 WHERE peer_id = ?1", params![peer]);
        }
    }

    /// Nothing is owed to `peer` any more.
    pub fn group_owed_drop(&self, peer: &str) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute("DELETE FROM group_owed WHERE peer_id = ?1", params![peer]);
        }
    }

    // ---- deleting ------------------------------------------------------------

    /// Deletes messages matching `cond` (with their clips, deposits and owed receipts).
    /// Returns the ids deleted.
    fn delete_where(&self, cond: &str, p: &[&dyn rusqlite::ToSql]) -> Vec<String> {
        let Ok(mut conn) = self.conn.lock() else { return Vec::new() };
        let Ok(tx) = conn.transaction() else { return Vec::new() };
        let ids: Vec<String> = match tx.prepare(&format!("SELECT message_id FROM messages WHERE {cond}")) {
            Ok(mut st) => st.query_map(p, |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default(),
            Err(_) => return Vec::new(),
        };
        for id in &ids {
            let _ = tx.execute("DELETE FROM voice_clips WHERE message_id = ?1", params![id]);
            let _ = tx.execute("DELETE FROM mail_deposits WHERE message_id = ?1", params![id]);
            let _ = tx.execute("DELETE FROM owed_acks WHERE message_id = ?1", params![id]);
            let _ = tx.execute("DELETE FROM group_receipts WHERE message_id = ?1", params![id]);
            let _ = tx.execute("DELETE FROM group_owed WHERE message_id = ?1", params![id]);
            let _ = tx.execute("DELETE FROM messages WHERE message_id = ?1", params![id]);
        }
        if tx.commit().is_err() {
            return Vec::new();
        }
        ids
    }

    pub fn delete_message(&self, message_id: &str) -> bool {
        !self.delete_where("message_id = ?1", &[&message_id]).is_empty()
    }

    /// Every message with `peer` (direct messages and calls).
    pub fn delete_conversation(&self, peer: &str) -> Vec<String> {
        self.delete_where(
            "(recipient_id = ?1 AND is_outgoing = 1) OR (sender_id = ?1 AND recipient_id IS NOT NULL AND is_outgoing = 0)",
            &[&peer],
        )
    }

    pub fn delete_group_history(&self, group_id: &str) -> Vec<String> {
        self.delete_where("group_id = ?1", &[&group_id])
    }

    pub fn delete_emergency_history(&self) -> Vec<String> {
        self.delete_where("recipient_id IS NULL AND group_id IS NULL", &[])
    }

    // ---- the mailbox: mail this device keeps for others -----------------------

    /// Keeps mail for `to` deposited by `depositor`. False when it is too big, the depositor
    /// already keeps too much here, or the recipient has too much waiting; the oldest mail is
    /// dropped to make room for the total.
    pub fn keep_mail(&self, mail_id: &str, to: &str, depositor: &str, sealed: &[u8], expires: u64, now: u64) -> bool {
        if sealed.len() > MAIL_ITEM_BYTES {
            return false;
        }
        let Ok(conn) = self.conn.lock() else { return false };
        let _ = conn.execute("DELETE FROM mailbox WHERE expires <= ?1", params![now as i64]);
        let exists = conn
            .prepare_cached("SELECT 1 FROM mailbox WHERE mail_id = ?1")
            .and_then(|mut s| s.exists(params![mail_id]))
            .unwrap_or(false);
        if exists {
            return true;
        }
        let one = |sql: &str, p: &[&dyn rusqlite::ToSql]| conn.query_row(sql, p, |r| r.get::<_, i64>(0)).unwrap_or(i64::MAX);
        let (n, bytes) = (
            one("SELECT COUNT(*) FROM mailbox WHERE depositor = ?1", &[&depositor]),
            one("SELECT COALESCE(SUM(size), 0) FROM mailbox WHERE depositor = ?1", &[&depositor]),
        );
        if n >= MAIL_PER_SENDER || bytes + sealed.len() as i64 > MAIL_PER_SENDER_BYTES {
            return false;
        }
        if one("SELECT COUNT(*) FROM mailbox WHERE to_id = ?1", &[&to]) >= MAIL_PER_RECIPIENT {
            return false;
        }
        // Room for the total: drop the oldest.
        loop {
            let total = one("SELECT COALESCE(SUM(size), 0) FROM mailbox", &[]);
            if total + sealed.len() as i64 <= MAIL_TOTAL_BYTES {
                break;
            }
            if conn
                .execute("DELETE FROM mailbox WHERE mail_id = (SELECT mail_id FROM mailbox ORDER BY stored_at, rowid LIMIT 1)", [])
                .unwrap_or(0)
                == 0
            {
                return false;
            }
        }
        conn.execute(
            "INSERT INTO mailbox (mail_id, to_id, depositor, sealed, size, expires, stored_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![mail_id, to, depositor, sealed, sealed.len() as i64, expires as i64, now as i64],
        )
        .is_ok()
    }

    /// Mail kept for `to`, oldest first, up to about `max_bytes`.
    pub fn mail_for(&self, to: &str, now: u64, max_bytes: usize) -> Vec<HeldMail> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut st) = conn.prepare(
            "SELECT mail_id, sealed FROM mailbox WHERE to_id = ?1 AND expires > ?2 ORDER BY stored_at, rowid LIMIT 64",
        ) else {
            return Vec::new();
        };
        let all: Vec<HeldMail> = st
            .query_map(params![to, now as i64], |r| Ok(HeldMail { mail_id: r.get(0)?, sealed: r.get(1)? }))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default();
        let mut used = 0;
        all.into_iter()
            .take_while(|m| {
                used += m.sealed.len() + 64;
                used <= max_bytes || used == m.sealed.len() + 64
            })
            .collect()
    }

    /// Recipients with mail waiting here.
    pub fn mail_recipients(&self, now: u64) -> Vec<String> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut st) = conn.prepare("SELECT DISTINCT to_id FROM mailbox WHERE expires > ?1 LIMIT 256") else {
            return Vec::new();
        };
        st.query_map(params![now as i64], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    /// The recipient took these: forget them (only mail kept for `to`).
    pub fn mail_taken(&self, to: &str, mail_ids: &[String]) {
        if let Ok(conn) = self.conn.lock() {
            for id in mail_ids {
                let _ = conn.execute("DELETE FROM mailbox WHERE mail_id = ?1 AND to_id = ?2", params![id, to]);
            }
        }
    }

    /// (items, recipients, bytes) kept for others.
    pub fn mailbox_usage(&self, now: u64) -> (u32, u32, u64) {
        let Ok(conn) = self.conn.lock() else { return (0, 0, 0) };
        conn.query_row(
            "SELECT COUNT(*), COUNT(DISTINCT to_id), COALESCE(SUM(size), 0) FROM mailbox WHERE expires > ?1",
            params![now as i64],
            |r| Ok((r.get::<_, i64>(0)?.max(0) as u32, r.get::<_, i64>(1)?.max(0) as u32, r.get::<_, i64>(2)?.max(0) as u64)),
        )
        .unwrap_or((0, 0, 0))
    }

    pub fn clear_mailbox(&self) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute("DELETE FROM mailbox", []);
        }
    }

    // ---- carried broadcasts and group messages ---------------------------------

    /// Keeps (or with no body only remembers) a message to carry. Over a limit, what goes first is
    /// the sender's own oldest, then the oldest group message, and emergencies last.
    pub fn carry_keep(&self, row: &CarriedRow, now: u64) -> bool {
        let Ok(mut conn) = self.conn.lock() else { return false };
        let Ok(tx) = conn.transaction() else { return false };
        let size = row.body.as_ref().map_or(0, |b| b.len()) as i64;
        let kind = i64::from(row.group_id.is_some());
        let new = tx
            .execute(
                "INSERT OR IGNORE INTO carried (id, kind, src, group_id, body, size, expires, stored_at, delivered)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![&row.id[..], kind, row.src, row.group_id, row.body, size, row.expires as i64, now as i64, row.delivered as i64],
            )
            .unwrap_or(0)
            > 0;
        if !new {
            return false;
        }
        let one = |sql: &str, p: &[&dyn rusqlite::ToSql]| tx.query_row(sql, p, |r| r.get::<_, i64>(0)).unwrap_or(0);
        // Remembered a little longer than it is carried, in case another device's copy lasts longer.
        let _ = tx.execute("UPDATE carried SET body = NULL, size = 0 WHERE expires <= ?1 AND body IS NOT NULL", params![now as i64]);
        let _ = tx.execute(
            "DELETE FROM carried WHERE expires <= ?1",
            params![now.saturating_sub(carry::CLOCK_SLACK_SECS) as i64],
        );
        let per_source = if kind == 0 { carry::MAX_BROADCASTS_PER_SOURCE } else { carry::MAX_GROUP_PER_SOURCE };
        let _ = tx.execute(
            "UPDATE carried SET body = NULL, size = 0 WHERE id IN (SELECT id FROM carried
             WHERE kind = ?1 AND src = ?2 AND body IS NOT NULL ORDER BY stored_at DESC, rowid DESC LIMIT -1 OFFSET ?3)",
            params![kind, row.src, per_source],
        );
        while one("SELECT COUNT(*) FROM carried WHERE body IS NOT NULL", &[]) > carry::MAX_ITEMS
            || one("SELECT COALESCE(SUM(size), 0) FROM carried", &[]) > carry::MAX_BYTES
        {
            let dropped = tx.execute(
                "UPDATE carried SET body = NULL, size = 0 WHERE id = (SELECT id FROM carried WHERE body IS NOT NULL
                 ORDER BY kind DESC, stored_at, rowid LIMIT 1)",
                [],
            );
            if dropped.unwrap_or(0) == 0 {
                break;
            }
        }
        let _ = tx.execute(
            "DELETE FROM carried WHERE id IN (SELECT id FROM carried WHERE body IS NULL ORDER BY stored_at DESC, rowid DESC LIMIT -1 OFFSET ?1)",
            params![carry::MAX_REMEMBERED],
        );
        tx.commit().is_ok()
    }

    /// Those of `ids` this device has neither kept nor dropped.
    pub fn carry_unknown(&self, ids: &[carry::Id]) -> Vec<carry::Id> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut st) = conn.prepare_cached("SELECT 1 FROM carried WHERE id = ?1") else { return Vec::new() };
        ids.iter().filter(|id| !st.exists(params![&id[..]]).unwrap_or(true)).copied().collect()
    }

    /// How many broadcasts of `src` came by here lately, kept or only remembered.
    pub fn carry_broadcasts_of(&self, src: &str) -> i64 {
        let Ok(conn) = self.conn.lock() else { return 0 };
        conn.query_row("SELECT COUNT(*) FROM carried WHERE kind = 0 AND src = ?1", params![src], |r| r.get(0)).unwrap_or(0)
    }

    /// What this device carries now, emergencies first.
    pub fn carry_list(&self, now: u64) -> Vec<carry::Id> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let sql = "SELECT id FROM carried WHERE body IS NOT NULL AND expires > ?1 ORDER BY kind, stored_at, rowid LIMIT ?2";
        let Ok(mut st) = conn.prepare_cached(sql) else { return Vec::new() };
        st.query_map(params![now as i64, carry::MAX_ITEMS], |r| r.get::<_, Vec<u8>>(0))
            .map(|rows| rows.flatten().filter_map(|b| b.try_into().ok()).collect())
            .unwrap_or_default()
    }

    /// The first of `ids` carried here that fit in `max_bytes`, at least one.
    pub fn carry_get(&self, ids: &[carry::Id], max_bytes: usize, now: u64) -> Vec<CarriedRow> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let sql = format!("{CARRIED_COLS} WHERE id = ?1 AND body IS NOT NULL AND expires > ?2");
        let Ok(mut st) = conn.prepare_cached(&sql) else { return Vec::new() };
        let (mut out, mut bytes) = (Vec::new(), 0);
        for id in ids {
            let Ok(row) = st.query_row(params![&id[..], now as i64], row_to_carried) else { continue };
            bytes += row.body.as_ref().map_or(0, Vec::len) + 64;
            if bytes > max_bytes && !out.is_empty() {
                break;
            }
            out.push(row);
        }
        out
    }

    /// Messages of a group this device couldn't open yet, oldest first. Those it didn't keep are
    /// forgotten, so that they can come again.
    pub fn carry_unopened(&self, group_id: &str, now: u64) -> Vec<CarriedRow> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let _ = conn.execute("DELETE FROM carried WHERE group_id = ?1 AND delivered = 0 AND body IS NULL", params![group_id]);
        let sql = format!(
            "{CARRIED_COLS} WHERE group_id = ?1 AND delivered = 0 AND body IS NOT NULL AND expires > ?2 ORDER BY stored_at, rowid"
        );
        let Ok(mut st) = conn.prepare_cached(&sql) else { return Vec::new() };
        st.query_map(params![group_id, now as i64], row_to_carried).map(|r| r.flatten().collect()).unwrap_or_default()
    }

    pub fn carry_opened(&self, id: &carry::Id) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute("UPDATE carried SET delivered = 1 WHERE id = ?1", params![&id[..]]);
        }
    }

    /// Forgets a message that turned out to be rubbish, so the real one can still come.
    pub fn carry_drop(&self, id: &carry::Id) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute("DELETE FROM carried WHERE id = ?1", params![&id[..]]);
        }
    }

    /// Stops carrying messages of groups other than `mine`.
    pub fn carry_only_groups(&self, mine: &[String]) {
        let Ok(conn) = self.conn.lock() else { return };
        let Ok(mut st) = conn.prepare("SELECT DISTINCT group_id FROM carried WHERE group_id IS NOT NULL AND body IS NOT NULL") else {
            return;
        };
        let all: Vec<String> = st.query_map([], |r| r.get(0)).map(|r| r.flatten().collect()).unwrap_or_default();
        for g in all.iter().filter(|g| !mine.contains(g)) {
            let _ = conn.execute("UPDATE carried SET body = NULL, size = 0 WHERE group_id = ?1", params![g]);
        }
    }

    /// The key of an earlier epoch, while messages sealed with it may still be carried.
    pub fn old_group_key(&self, group_id: &str, epoch: u32, now: u64) -> Option<[u8; 32]> {
        let conn = self.conn.lock().ok()?;
        let key: Vec<u8> = conn
            .query_row(
                "SELECT key FROM group_keys WHERE group_id = ?1 AND epoch = ?2 AND retired > ?3",
                params![group_id, epoch as i64, now.saturating_sub(carry::KEEP_GROUP_SECS) as i64],
                |r| r.get(0),
            )
            .ok()?;
        key.try_into().ok()
    }

    // ---- the sender's side of the mailbox --------------------------------------

    /// Devices a message was deposited with, what they answered, and when they were asked.
    pub fn deposits(&self, message_id: &str) -> Vec<(String, Deposit, u64)> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut st) = conn.prepare("SELECT holder, held, at FROM mail_deposits WHERE message_id = ?1") else {
            return Vec::new();
        };
        st.query_map(params![message_id], |r| {
            let answer = match r.get::<_, i64>(1)? {
                1 => Deposit::Held,
                2 => Deposit::Refused,
                _ => Deposit::Waiting,
            };
            Ok((r.get(0)?, answer, r.get::<_, i64>(2)? as u64))
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// `holder` is asked (again) to keep the message.
    pub fn note_deposit(&self, message_id: &str, holder: &str, now: u64) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "INSERT INTO mail_deposits (message_id, holder, at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(message_id, holder) DO UPDATE SET held = 0, at = ?3",
                params![message_id, holder, now as i64],
            );
        }
    }

    /// `holder` keeps (or refused) the messages whose mail ids are `ids`.
    pub fn deposit_answer(&self, holder: &str, ids: &[String], held: bool) {
        if let Ok(conn) = self.conn.lock() {
            for id in ids {
                // Refused stays noted, so the same device isn't asked again and again. One refused
                // part of a voice message counts for all of it.
                let _ = conn.execute(
                    "UPDATE mail_deposits SET held = ?3 WHERE message_id = ?1 AND holder = ?2 AND held != 2",
                    params![id, holder, if held { 1 } else { 2 }],
                );
            }
        }
    }

    // ---- delivery receipts owed for mail ----------------------------------------

    pub fn owe_ack(&self, peer: &str, message_id: &str) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "INSERT OR IGNORE INTO owed_acks (peer_id, message_id) VALUES (?1, ?2)",
                params![peer, message_id],
            );
        }
    }

    /// Peers owed delivery receipts for mail, with up to `limit` message ids each.
    pub fn owed_acks(&self, limit: u32) -> Vec<(String, Vec<String>)> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut st) = conn.prepare("SELECT peer_id, message_id FROM owed_acks ORDER BY rowid LIMIT 512") else {
            return Vec::new();
        };
        let rows: Vec<(String, String)> =
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|rows| rows.flatten().collect()).unwrap_or_default();
        let mut out: Vec<(String, Vec<String>)> = Vec::new();
        for (peer, id) in rows {
            match out.iter_mut().find(|(p, _)| *p == peer) {
                Some((_, ids)) if ids.len() < limit as usize => ids.push(id),
                Some(_) => {}
                None => out.push((peer, vec![id])),
            }
        }
        out
    }

    pub fn acks_sent(&self, peer: &str, ids: &[String]) {
        if let Ok(conn) = self.conn.lock() {
            for id in ids {
                let _ = conn.execute("DELETE FROM owed_acks WHERE peer_id = ?1 AND message_id = ?2", params![peer, id]);
            }
        }
    }

    /// Forward-only status transitions (Pending → Sent → Delivered; Pending/Sent → Failed).
    /// When `recipient` is given, only that recipient's message can be updated
    /// (an ACK must come from the peer it was addressed to). Returns true if changed.
    pub fn set_status(&self, message_id: &str, status: DeliveryStatus, recipient: Option<&str>) -> bool {
        let Ok(conn) = self.conn.lock() else { return false };
        let new = status_to_i64(status);
        let sql = format!(
            "UPDATE messages SET status = ?1,
                delivered_at = CASE WHEN ?1 IN (2, 4) AND delivered_at IS NULL THEN ?4 ELSE delivered_at END,
                read_at = CASE WHEN ?1 = 4 THEN ?4 ELSE read_at END
             WHERE message_id = ?2 AND is_outgoing = 1 AND status IN {} AND (?3 IS NULL OR recipient_id = ?3)",
            allowed_from(status)
        );
        conn.execute(&sql, params![new, message_id, recipient, now_secs() as i64])
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    pub fn outbox(&self, limit: u32) -> Vec<OutboxItem> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = conn.prepare(
            "SELECT message_id, recipient_id, sender_name, text, timestamp_epoch, attempts, last_attempt,
                    MAX(timestamp_epoch, retried_at),
                    EXISTS (SELECT 1 FROM voice_clips v WHERE v.message_id = messages.message_id), status
             FROM messages
             WHERE is_outgoing = 1 AND status IN (0, 1, 5) AND recipient_id IS NOT NULL
             ORDER BY timestamp_epoch ASC LIMIT ?1",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map(params![limit], |r| {
            Ok(OutboxItem {
                message_id: r.get(0)?,
                recipient_id: r.get(1)?,
                sender_name: r.get(2)?,
                text: r.get(3)?,
                timestamp: r.get::<_, i64>(4)? as u64,
                attempts: r.get::<_, i64>(5)? as u32,
                last_attempt: r.get::<_, i64>(6)? as u64,
                queued_at: r.get::<_, i64>(7)?.max(0) as u64,
                voice: r.get::<_, i64>(8)? != 0,
                held: r.get::<_, i64>(9)? == 5,
            })
        });
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Puts a failed outgoing direct message back in the queue with a fresh count and a fresh
    /// expiry. Returns false when it isn't one.
    pub fn requeue_failed(&self, message_id: &str, now: u64) -> bool {
        let Ok(conn) = self.conn.lock() else { return false };
        conn.execute(
            "UPDATE messages SET status = 0, attempts = 0, last_attempt = 0, retried_at = ?2
             WHERE message_id = ?1 AND is_outgoing = 1 AND status = 3 AND recipient_id IS NOT NULL",
            params![message_id, now as i64],
        )
        .map(|n| n > 0)
        .unwrap_or(false)
    }

    /// Makes `recipient`'s queued messages due now (a new path to it opened). True when any were.
    pub fn retry_now(&self, recipient: &str) -> bool {
        let Ok(conn) = self.conn.lock() else { return false };
        conn.execute(
            "UPDATE messages SET last_attempt = 0
             WHERE is_outgoing = 1 AND status IN (0, 1, 5) AND recipient_id = ?1 AND last_attempt > 0",
            params![recipient],
        )
        .map(|n| n > 0)
        .unwrap_or(false)
    }

    /// Messages waiting for delivery, per recipient.
    pub fn queued_counts(&self) -> HashMap<String, u32> {
        let Ok(conn) = self.conn.lock() else { return HashMap::new() };
        let Ok(mut stmt) = conn.prepare(
            "SELECT recipient_id, COUNT(*) FROM messages
             WHERE is_outgoing = 1 AND status IN (0, 1, 5) AND recipient_id IS NOT NULL
             GROUP BY recipient_id",
        ) else {
            return HashMap::new();
        };
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as u32)))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    pub fn mark_attempt(&self, message_id: &str, now: u64) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "UPDATE messages SET attempts = attempts + 1, last_attempt = ?2 WHERE message_id = ?1",
                params![message_id, now as i64],
            );
        }
    }

    pub fn message_exists(&self, message_id: &str) -> bool {
        let Ok(conn) = self.conn.lock() else { return false };
        conn.prepare_cached("SELECT 1 FROM messages WHERE message_id = ?1")
            .and_then(|mut s| s.exists(params![message_id]))
            .unwrap_or(false)
    }

    // ---- known peers -------------------------------------------------------

    /// Records a sighting. `appeared` = the peer just (re)appeared, which counts as a new connection;
    /// otherwise only the name, address and last-seen time are refreshed.
    pub fn upsert_known_peer(&self, peer_id: &str, name: &str, ip: &str, port: u16, now: u64, appeared: bool) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "INSERT INTO known_peers (peer_id, display_name, last_ip, last_port, first_seen, last_seen)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)
                 ON CONFLICT(peer_id) DO UPDATE SET
                    display_name = excluded.display_name,
                    last_ip = CASE WHEN excluded.last_ip != '' THEN excluded.last_ip ELSE last_ip END,
                    last_port = CASE WHEN excluded.last_ip != '' THEN excluded.last_port ELSE last_port END,
                    last_seen = MAX(last_seen, excluded.last_seen),
                    connection_count = connection_count + ?6",
                params![peer_id, name, ip, port, now as i64, appeared as i64],
            );
        }
    }

    /// Keeps the peer's last known battery and ring status. Unknown values (a peer heard only
    /// over LoRa, whose hello leaves status out) never overwrite known ones.
    pub fn set_known_status(&self, peer_id: &str, battery: u8, charging: bool, sound: u8, volume: u8, avatar: u16) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "UPDATE known_peers SET
                    battery = CASE WHEN ?2 <= 100 THEN ?2 ELSE battery END,
                    charging = CASE WHEN ?2 <= 100 THEN ?3 ELSE charging END,
                    sound = CASE WHEN ?4 != 0 THEN ?4 ELSE sound END,
                    volume = CASE WHEN ?4 != 0 THEN ?5 ELSE volume END,
                    avatar = CASE WHEN ?6 != 0 THEN ?6 ELSE avatar END
                 WHERE peer_id = ?1",
                params![peer_id, battery as i64, charging as i64, sound as i64, volume as i64, avatar as i64],
            );
        }
    }

    /// The TerraLink version the peer runs now.
    pub fn set_known_app(&self, peer_id: &str, app: &str) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute("UPDATE known_peers SET app = ?2 WHERE peer_id = ?1", params![peer_id, app]);
        }
    }

    pub fn touch_known_peer(&self, peer_id: &str, now: u64) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "UPDATE known_peers SET last_seen = MAX(last_seen, ?2) WHERE peer_id = ?1",
                params![peer_id, now as i64],
            );
        }
    }

    pub fn get_known_peers(&self) -> Vec<SavedPeerRecord> {
        self.query_known(None)
    }

    pub fn known_peer(&self, peer_id: &str) -> Option<SavedPeerRecord> {
        self.query_known(Some(peer_id)).into_iter().next()
    }

    fn query_known(&self, peer_id: Option<&str>) -> Vec<SavedPeerRecord> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = conn.prepare_cached(
            "SELECT peer_id, display_name, last_ip, last_port, first_seen, last_seen, connection_count,
                    is_trusted, is_blocked, has_request, battery, charging, sound, volume, avatar
             FROM known_peers WHERE ?1 IS NULL OR peer_id = ?1
             ORDER BY is_trusted DESC, last_seen DESC LIMIT 500",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map(params![peer_id], |r| {
            Ok(SavedPeerRecord {
                peer_id: r.get(0)?,
                display_name: r.get(1)?,
                last_ip: r.get(2)?,
                last_port: r.get::<_, i64>(3)?.clamp(0, u16::MAX as i64) as u16,
                first_seen_epoch: r.get::<_, i64>(4)?.max(0) as u64,
                last_seen_epoch: r.get::<_, i64>(5)?.max(0) as u64,
                connection_count: r.get::<_, i64>(6)?.clamp(0, u32::MAX as i64) as u32,
                is_trusted: r.get::<_, i64>(7)? != 0,
                is_blocked: r.get::<_, i64>(8)? != 0,
                has_request: r.get::<_, i64>(9)? != 0,
                battery_percent: r.get::<_, i64>(10)?.clamp(0, 255) as u8,
                battery_charging: r.get::<_, i64>(11)? != 0,
                sound_mode: SoundMode::from_wire(r.get::<_, i64>(12)?.clamp(0, 255) as u8),
                volume_percent: r.get::<_, i64>(13)?.clamp(0, 255) as u8,
                avatar: r.get::<_, i64>(14)?.clamp(0, u16::MAX as i64) as u16,
            })
        });
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Blocking clears trust and any pending message request. Creates the row if needed.
    pub fn set_peer_blocked(&self, peer_id: &str, blocked: bool, now: u64) -> Result<(), TerraLinkError> {
        let conn = self.conn.lock().map_err(|_| TerraLinkError::StorageFailure)?;
        conn.execute(
            "INSERT INTO known_peers (peer_id, display_name, last_ip, last_port, first_seen, last_seen,
                                      connection_count, is_blocked)
             VALUES (?1, '', '', 0, ?3, ?3, 0, ?2)
             ON CONFLICT(peer_id) DO UPDATE SET is_blocked = ?2,
                is_trusted = CASE WHEN ?2 = 1 THEN 0 ELSE is_trusted END,
                has_request = CASE WHEN ?2 = 1 THEN 0 ELSE has_request END",
            params![peer_id, blocked as i64, now as i64],
        )
        .map(|_| ())
        .map_err(|_| TerraLinkError::StorageFailure)
    }

    /// Trusting clears a block and accepts any pending message request.
    pub fn set_peer_trusted(&self, peer_id: &str, trusted: bool, now: u64) -> Result<(), TerraLinkError> {
        let conn = self.conn.lock().map_err(|_| TerraLinkError::StorageFailure)?;
        conn.execute(
            "INSERT INTO known_peers (peer_id, display_name, last_ip, last_port, first_seen, last_seen,
                                      connection_count, is_trusted)
             VALUES (?1, '', '', 0, ?3, ?3, 0, ?2)
             ON CONFLICT(peer_id) DO UPDATE SET is_trusted = ?2,
                is_blocked = CASE WHEN ?2 = 1 THEN 0 ELSE is_blocked END,
                has_request = CASE WHEN ?2 = 1 THEN 0 ELSE has_request END",
            params![peer_id, trusted as i64, now as i64],
        )
        .map(|_| ())
        .map_err(|_| TerraLinkError::StorageFailure)
    }

    /// Flags a pending message request from an untrusted peer.
    pub fn mark_request(&self, peer_id: &str, name: &str, now: u64) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "INSERT INTO known_peers (peer_id, display_name, last_ip, last_port, first_seen, last_seen,
                                          connection_count, has_request)
                 VALUES (?1, ?2, '', 0, ?3, ?3, 0, 1)
                 ON CONFLICT(peer_id) DO UPDATE SET has_request = 1",
                params![peer_id, name, now as i64],
            );
        }
    }

    /// (blocked, trusted) PeerIDs, loaded once at start for in-memory filtering.
    pub fn load_blocked_and_trusted_sets(&self) -> (HashSet<String>, HashSet<String>) {
        let mut blocked = HashSet::new();
        let mut trusted = HashSet::new();
        if let Ok(conn) = self.conn.lock() {
            if let Ok(mut stmt) =
                conn.prepare("SELECT peer_id, is_blocked FROM known_peers WHERE is_blocked = 1 OR is_trusted = 1")
            {
                if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0))) {
                    for (id, is_blocked) in rows.flatten() {
                        if is_blocked {
                            blocked.insert(id);
                        } else {
                            trusted.insert(id);
                        }
                    }
                }
            }
        }
        (blocked, trusted)
    }

    pub fn get_setting(&self, key: &str) -> Option<String> {
        use rusqlite::OptionalExtension;
        let conn = self.conn.lock().ok()?;
        conn.query_row("SELECT value FROM settings WHERE key = ?1", params![key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn set_setting(&self, key: &str, value: &str) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            );
        }
    }

    /// Saved addresses kept connected: (address, port, label), oldest first.
    pub fn pinned_sites(&self) -> Vec<(String, u16, String)> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut st) = conn.prepare("SELECT address, port, label FROM pinned_sites ORDER BY rowid") else {
            return Vec::new();
        };
        st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u16>(1)?, r.get::<_, String>(2)?)))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    pub fn put_pinned_site(&self, address: &str, port: u16, label: &str) -> Result<(), TerraLinkError> {
        let conn = self.conn.lock().map_err(|_| TerraLinkError::StorageFailure)?;
        conn.execute(
            "INSERT INTO pinned_sites (address, port, label) VALUES (?1, ?2, ?3)
             ON CONFLICT(address, port) DO UPDATE SET label = excluded.label",
            params![address, port, label],
        )
        .map(|_| ())
        .map_err(|_| TerraLinkError::StorageFailure)
    }

    pub fn delete_pinned_site(&self, address: &str, port: u16) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute("DELETE FROM pinned_sites WHERE address = ?1 AND port = ?2", params![address, port]);
        }
    }

    /// Remembers a peer's verified Ed25519 key (learned from a handshake or signed broadcast).
    /// The PeerID is derived from the key, so a stored key never changes for a given PeerID.
    pub fn put_peer_key(&self, peer_id: &str, ed_pub: &[u8; 32]) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "INSERT INTO peer_keys (peer_id, ed25519_pub) VALUES (?1, ?2)
                 ON CONFLICT(peer_id) DO UPDATE SET ed25519_pub = excluded.ed25519_pub
                 WHERE peer_keys.ed25519_pub != excluded.ed25519_pub",
                params![peer_id, &ed_pub[..]],
            );
        }
    }

    /// Returns (key, verified) when the peer's key is known.
    pub fn peer_key(&self, peer_id: &str) -> Option<([u8; 32], bool)> {
        use rusqlite::OptionalExtension;
        let conn = self.conn.lock().ok()?;
        let (blob, verified): (Vec<u8>, i64) = conn
            .query_row(
                "SELECT ed25519_pub, verified FROM peer_keys WHERE peer_id = ?1",
                params![peer_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten()?;
        Some((<[u8; 32]>::try_from(blob.as_slice()).ok()?, verified != 0))
    }

    /// Sets the "verified" flag; returns false when the peer's key is not known yet.
    pub fn set_peer_verified(&self, peer_id: &str, verified: bool) -> bool {
        let Ok(conn) = self.conn.lock() else { return false };
        conn.execute(
            "UPDATE peer_keys SET verified = ?2 WHERE peer_id = ?1",
            params![peer_id, verified as i64],
        )
        .map(|n| n > 0)
        .unwrap_or(false)
    }

    pub fn peer_stats(&self, peer_id: &str) -> PeerStats {
        let Ok(conn) = self.conn.lock() else { return PeerStats::default() };
        conn.query_row(
            "SELECT MIN(timestamp_epoch),
                    COALESCE(SUM(is_outgoing = 1 AND call_outcome IS NULL), 0),
                    COALESCE(SUM(is_outgoing = 0 AND call_outcome IS NULL), 0),
                    COALESCE(SUM(call_outcome IS NOT NULL), 0)
             FROM messages
             WHERE (recipient_id = ?1 AND is_outgoing = 1)
                OR (sender_id = ?1 AND recipient_id IS NOT NULL AND is_outgoing = 0)",
            params![peer_id],
            |r| {
                Ok(PeerStats {
                    first_contact: r.get::<_, Option<i64>>(0)?.map(|v| v as u64),
                    sent: r.get::<_, i64>(1)? as u32,
                    received: r.get::<_, i64>(2)? as u32,
                    calls: r.get::<_, i64>(3)? as u32,
                })
            },
        )
        .unwrap_or_default()
    }

    #[cfg(test)]
    pub fn get_message(&self, message_id: &str) -> Option<ChatMessage> {
        use rusqlite::OptionalExtension;
        let conn = self.conn.lock().ok()?;
        conn.query_row(
            &format!("SELECT {SELECT_COLS} FROM messages WHERE message_id = ?1"),
            params![message_id],
            row_to_message,
        )
        .optional()
        .ok()
        .flatten()
    }

    /// Unread incoming messages per conversation.
    pub fn unread_counts(&self) -> Vec<crate::UnreadCount> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = conn.prepare(
            "SELECT CASE WHEN group_id IS NOT NULL OR recipient_id IS NULL THEN NULL ELSE sender_id END AS peer,
                    group_id, COUNT(*)
             FROM messages WHERE is_outgoing = 0 AND seen = 0 GROUP BY peer, group_id",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            Ok(crate::UnreadCount {
                peer_id: r.get(0)?,
                count: r.get::<_, i64>(2)?.max(0) as u32,
                group_id: r.get(1)?,
            })
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// Marks a conversation's incoming messages seen (`peer` None = the Emergency Channel).
    /// With `receipts`, direct messages are left waiting for their read receipt. True when any
    /// were unseen.
    pub fn mark_seen(&self, peer: Option<&str>, receipts: bool) -> bool {
        let Ok(conn) = self.conn.lock() else { return false };
        let n = match peer {
            Some(p) => conn.execute(
                "UPDATE messages SET seen = CASE WHEN ?2 AND call_mode IS NULL THEN 2 ELSE 1 END, read_at = ?3
                 WHERE is_outgoing = 0 AND seen = 0 AND sender_id = ?1 AND recipient_id IS NOT NULL",
                params![p, receipts, now_secs() as i64],
            ),
            None => conn.execute(
                "UPDATE messages SET seen = 1, read_at = ?1 WHERE is_outgoing = 0 AND seen = 0 AND recipient_id IS NULL AND group_id IS NULL",
                params![now_secs() as i64],
            ),
        };
        n.map(|n| n > 0).unwrap_or(false)
    }

    /// Marks a group's incoming messages seen, and with `receipts` owes their senders read
    /// receipts. True when any were unseen.
    pub fn mark_group_seen(&self, group_id: &str, receipts: bool) -> bool {
        let Ok(mut conn) = self.conn.lock() else { return false };
        let Ok(tx) = conn.transaction() else { return false };
        let now = now_secs() as i64;
        if receipts {
            let _ = tx.execute(
                "INSERT INTO group_owed (peer_id, message_id, read, since)
                 SELECT sender_id, message_id, 1, ?2 FROM messages
                 WHERE is_outgoing = 0 AND seen = 0 AND group_id = ?1 AND call_mode IS NULL
                 ON CONFLICT (peer_id, message_id) DO UPDATE SET read = 1, sent = 0",
                params![group_id, now],
            );
        }
        let n = tx
            .execute(
                "UPDATE messages SET seen = 1, read_at = ?2 WHERE is_outgoing = 0 AND seen = 0 AND group_id = ?1",
                params![group_id, now],
            )
            .unwrap_or(0);
        tx.commit().is_ok() && n > 0
    }

    /// A group's messages, oldest first: the last `limit`, or the `limit` before `before_id`.
    pub fn group_history(&self, group_id: &str, before_id: Option<&str>, limit: u32) -> Vec<ChatMessage> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let limit = limit.clamp(1, 2000);
        let cond = if before_id.is_some() {
            "AND (timestamp_epoch, rowid) < (SELECT timestamp_epoch, rowid FROM messages WHERE message_id = ?3)"
        } else {
            ""
        };
        let sql = format!(
            "SELECT {SELECT_COLS} FROM messages WHERE group_id = ?1 {cond}
             ORDER BY timestamp_epoch DESC, rowid DESC LIMIT ?2"
        );
        let Ok(mut stmt) = conn.prepare(&sql) else { return Vec::new() };
        let rows = match before_id {
            Some(b) => stmt.query_map(params![group_id, limit, b], row_to_message),
            None => stmt.query_map(params![group_id, limit], row_to_message),
        };
        let mut out: Vec<ChatMessage> = rows.map(|r| r.flatten().collect()).unwrap_or_default();
        out.reverse();
        out
    }

    // ---- groups -------------------------------------------------------------

    /// Saves a group and its members (replacing what was stored).
    pub fn save_group(&self, g: &crate::groups::Group) -> bool {
        let Ok(mut conn) = self.conn.lock() else { return false };
        let Ok(tx) = conn.transaction() else { return false };
        let ok = tx
            .execute(
                "INSERT INTO groups (group_id, name, admin, epoch, key, prev_epoch, prev_key, rotated_at, created, left_group, version)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(group_id) DO UPDATE SET name = ?2, admin = ?3, epoch = ?4, key = ?5, prev_epoch = ?6,
                   prev_key = ?7, rotated_at = ?8, left_group = ?10, version = ?11",
                params![
                    g.id,
                    g.name,
                    g.admin,
                    g.epoch as i64,
                    &g.key[..],
                    g.prev.map(|p| p.0 as i64),
                    g.prev.as_ref().map(|p| p.1.to_vec()),
                    g.rotated_at as i64,
                    g.created as i64,
                    g.left as i64,
                    g.version as i64,
                ],
            )
            .is_ok()
            && match &g.prev {
                // Out of the group: its keys go.
                _ if g.left => tx.execute("DELETE FROM group_keys WHERE group_id = ?1", params![g.id]).is_ok(),
                Some((epoch, key)) => {
                    let old = now_secs().saturating_sub(carry::KEEP_GROUP_SECS) as i64;
                    tx.execute("DELETE FROM group_keys WHERE retired <= ?1", params![old]).is_ok()
                        && tx
                            .execute(
                                "INSERT OR IGNORE INTO group_keys (group_id, epoch, key, retired) VALUES (?1, ?2, ?3, ?4)",
                                params![g.id, *epoch as i64, &key[..], g.rotated_at as i64],
                            )
                            .is_ok()
                }
                None => true,
            }
            && tx.execute("DELETE FROM group_members WHERE group_id = ?1", params![g.id]).is_ok()
            && g.members.iter().all(|m| {
                tx.execute(
                    "INSERT INTO group_members (group_id, peer_id, name, acked_epoch) VALUES (?1, ?2, ?3, ?4)",
                    params![g.id, m.id, m.name, m.acked as i64],
                )
                .is_ok()
            });
        ok && tx.commit().is_ok()
    }

    /// Forgets a group: its members, messages and voice clips. Its notices stay.
    pub fn delete_group(&self, group_id: &str) -> bool {
        self.delete_group_history(group_id);
        let Ok(mut conn) = self.conn.lock() else { return false };
        let Ok(tx) = conn.transaction() else { return false };
        let ok = tx.execute("DELETE FROM group_members WHERE group_id = ?1", params![group_id]).is_ok()
            && tx.execute("DELETE FROM group_keys WHERE group_id = ?1", params![group_id]).is_ok()
            && tx.execute("DELETE FROM groups WHERE group_id = ?1", params![group_id]).is_ok();
        ok && tx.commit().is_ok()
    }

    pub fn save_notice(&self, n: &crate::groups::Notice) -> bool {
        let Ok(conn) = self.conn.lock() else { return false };
        conn.execute(
            "INSERT OR REPLACE INTO group_notices (group_id, peer_id, removed, epoch, pending) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                n.group_id,
                n.peer,
                (n.kind == crate::groups::NoticeKind::Removed) as i64,
                n.epoch as i64,
                n.pending as i64
            ],
        )
        .is_ok()
    }

    pub fn delete_notice(&self, group_id: &str, peer: &str) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute("DELETE FROM group_notices WHERE group_id = ?1 AND peer_id = ?2", params![group_id, peer]);
        }
    }

    pub fn load_notices(&self) -> Vec<crate::groups::Notice> {
        use crate::groups::{Notice, NoticeKind};
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = conn.prepare("SELECT group_id, peer_id, removed, epoch, pending FROM group_notices") else {
            return Vec::new();
        };
        stmt.query_map([], |r| {
            Ok(Notice {
                group_id: r.get(0)?,
                peer: r.get(1)?,
                kind: if r.get::<_, i64>(2)? != 0 { NoticeKind::Removed } else { NoticeKind::Leave },
                epoch: r.get::<_, i64>(3)? as u32,
                pending: r.get::<_, i64>(4)? != 0,
            })
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// Every group this device is or was in.
    pub fn load_groups(&self) -> Vec<crate::groups::Group> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = conn.prepare(
            "SELECT group_id, name, admin, epoch, key, prev_epoch, prev_key, rotated_at, created, left_group, version FROM groups",
        ) else {
            return Vec::new();
        };
        let mut groups: Vec<crate::groups::Group> = stmt
            .query_map([], |r| {
                let key: Vec<u8> = r.get(4)?;
                let prev_key: Option<Vec<u8>> = r.get(6)?;
                let prev = match (r.get::<_, Option<i64>>(5)?, prev_key.and_then(|k| <[u8; 32]>::try_from(k).ok())) {
                    (Some(e), Some(k)) => Some((e as u32, k)),
                    _ => None,
                };
                Ok(crate::groups::Group {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    admin: r.get(2)?,
                    epoch: r.get::<_, i64>(3)? as u32,
                    version: r.get::<_, i64>(10)? as u32,
                    key: <[u8; 32]>::try_from(key).unwrap_or([0; 32]),
                    prev,
                    rotated_at: r.get::<_, i64>(7)? as u64,
                    created: r.get::<_, i64>(8)? as u64,
                    left: r.get::<_, i64>(9)? != 0,
                    members: Vec::new(),
                })
            })
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default();
        let Ok(mut mstmt) =
            conn.prepare("SELECT peer_id, name, acked_epoch FROM group_members WHERE group_id = ?1 ORDER BY rowid")
        else {
            return groups;
        };
        for g in groups.iter_mut() {
            g.members = mstmt
                .query_map(params![g.id], |r| {
                    Ok(crate::groups::Member { id: r.get(0)?, name: r.get(1)?, acked: r.get::<_, i64>(2)? as u32 })
                })
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default();
        }
        groups
    }

    /// Direct messages from `peer` that were seen and whose read receipt is still to be sent.
    pub fn pending_receipts(&self, peer: &str, limit: u32) -> Vec<String> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = conn.prepare(
            "SELECT message_id FROM messages
             WHERE is_outgoing = 0 AND seen = 2 AND sender_id = ?1 AND recipient_id IS NOT NULL
             ORDER BY timestamp_epoch ASC LIMIT ?2",
        ) else {
            return Vec::new();
        };
        stmt.query_map(params![peer, limit], |r| r.get(0))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// Peers owed read receipts.
    pub fn receipt_peers(&self) -> Vec<String> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = conn.prepare(
            "SELECT DISTINCT sender_id FROM messages WHERE is_outgoing = 0 AND seen = 2 AND recipient_id IS NOT NULL LIMIT 64",
        ) else {
            return Vec::new();
        };
        stmt.query_map([], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    /// The read receipts for `ids` went out, or never will.
    pub fn receipts_done(&self, ids: &[String]) {
        let Ok(conn) = self.conn.lock() else { return };
        for id in ids {
            let _ = conn.execute("UPDATE messages SET seen = 1 WHERE message_id = ?1 AND seen = 2", params![id]);
        }
    }

    /// Read receipts were turned off: none are owed any more.
    pub fn drop_pending_receipts(&self) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute("UPDATE messages SET seen = 1 WHERE is_outgoing = 0 AND seen = 2", []);
            // In groups they go back to saying "delivered", which may not have gone out yet.
            let _ = conn.execute("UPDATE group_owed SET read = 0 WHERE read = 1 AND sent = 0", []);
        }
    }

    /// The `limit` messages before `before_id` in a conversation (`peer` None = the Emergency
    /// Channel), oldest first: for scrolling back.
    pub fn get_history_before(&self, peer: Option<&str>, before_id: &str, limit: u32) -> Vec<ChatMessage> {
        let mut out = self.conversation(
            peer,
            "(timestamp_epoch, rowid) < (SELECT timestamp_epoch, rowid FROM messages WHERE message_id = :mid)",
            &[(":mid", &before_id)],
            "timestamp_epoch DESC, rowid DESC",
            limit,
        );
        out.reverse();
        out
    }

    /// A conversation from message `from_id` on, oldest first (at most `limit`): for jumping to a
    /// search result.
    pub fn get_history_from(&self, peer: Option<&str>, from_id: &str, limit: u32) -> Vec<ChatMessage> {
        self.conversation(
            peer,
            "(timestamp_epoch, rowid) >= (SELECT timestamp_epoch, rowid FROM messages WHERE message_id = :mid)",
            &[(":mid", &from_id)],
            "timestamp_epoch ASC, rowid ASC",
            limit,
        )
    }

    /// Messages in a conversation whose text contains `query` (case-insensitive for Latin
    /// letters), newest first. Call records are left out.
    pub fn search(&self, peer: Option<&str>, query: &str, limit: u32) -> Vec<ChatMessage> {
        let q = query.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let pattern = format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        self.conversation(
            peer,
            "call_mode IS NULL AND text LIKE :q ESCAPE '\\'",
            &[(":q", &pattern)],
            "timestamp_epoch DESC, rowid DESC",
            limit,
        )
    }

    /// One conversation's messages that also match `cond`, in `order`.
    fn conversation(
        &self,
        peer: Option<&str>,
        cond: &str,
        extra: &[(&str, &dyn rusqlite::ToSql)],
        order: &str,
        limit: u32,
    ) -> Vec<ChatMessage> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let limit = limit.clamp(1, 2000);
        let channel = match peer {
            Some(_) => {
                "((recipient_id = :peer AND is_outgoing = 1)
                  OR (sender_id = :peer AND recipient_id IS NOT NULL AND is_outgoing = 0))"
            }
            None => "recipient_id IS NULL AND group_id IS NULL",
        };
        let sql = format!("SELECT {SELECT_COLS} FROM messages WHERE {channel} AND {cond} ORDER BY {order} LIMIT :limit");
        let Ok(mut stmt) = conn.prepare(&sql) else { return Vec::new() };
        let mut params: Vec<(&str, &dyn rusqlite::ToSql)> = extra.to_vec();
        params.push((":limit", &limit));
        if let Some(p) = &peer {
            params.push((":peer", p));
        }
        stmt.query_map(params.as_slice(), row_to_message)
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    pub fn get_history(&self, peer_id: Option<&str>, limit: u32) -> Vec<ChatMessage> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let limit = limit.clamp(1, 1000);
        let mut results = Vec::with_capacity(limit.min(200) as usize);
        let collect = |stmt: rusqlite::Result<rusqlite::Statement<'_>>,
                       p: &[&dyn rusqlite::ToSql],
                       results: &mut Vec<ChatMessage>| {
            if let Ok(mut stmt) = stmt {
                if let Ok(rows) = stmt.query_map(p, row_to_message) {
                    results.extend(rows.flatten());
                }
            }
        };
        match peer_id {
            Some(pid) => collect(
                conn.prepare(&format!(
                    "SELECT {SELECT_COLS} FROM messages
                     WHERE (recipient_id = ?1 AND is_outgoing = 1)
                        OR (sender_id = ?1 AND recipient_id IS NOT NULL AND is_outgoing = 0)
                     ORDER BY timestamp_epoch DESC, rowid DESC LIMIT ?2"
                )),
                &[&pid, &limit],
                &mut results,
            ),
            None => collect(
                conn.prepare(&format!(
                    "SELECT {SELECT_COLS} FROM messages WHERE recipient_id IS NULL AND group_id IS NULL
                     ORDER BY timestamp_epoch DESC, rowid DESC LIMIT ?1"
                )),
                &[&limit],
                &mut results,
            ),
        }
        results.reverse();
        results
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// An incoming message that should alert: not a message request, and not a call record unless
/// the call was missed.
fn counts_as_unread(m: &ChatMessage) -> bool {
    !m.is_outgoing && !m.is_request && m.call.is_none_or(|c| c.outcome == CallOutcome::Missed)
}

/// Counts of a message's receipts; None when it has none to count.
fn counts(members: i64, delivered: i64, read: i64) -> Option<GroupReceipts> {
    (members > 0).then_some(GroupReceipts { members: members as u32, delivered: delivered as u32, read: read as u32 })
}

fn row_to_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatMessage> {
    Ok(ChatMessage {
        message_id: row.get(0)?,
        sender_id: row.get(1)?,
        sender_name: row.get(2)?,
        recipient_id: row.get(3)?,
        text: row.get(4)?,
        timestamp_epoch: row.get::<_, i64>(5)? as u64,
        hops: row.get::<_, i64>(6)? as u8,
        is_outgoing: row.get::<_, i64>(7)? != 0,
        status: status_from_i64(row.get(8)?),
        call: match (row.get::<_, Option<i64>>(9)?, row.get::<_, Option<i64>>(10)?) {
            (Some(mode), Some(outcome)) => Some(CallRecord {
                mode: if mode == 1 { CallMode::PushToTalk } else { CallMode::FullDuplex },
                outcome: outcome_from_i64(outcome),
                duration_secs: row.get::<_, Option<i64>>(11)?.unwrap_or(0).max(0) as u32,
            }),
            _ => None,
        },
        is_request: row.get::<_, i64>(12)? != 0,
        group_id: row.get(13)?,
        voice: match (row.get::<_, Option<i64>>(14)?, row.get::<_, Option<Vec<u8>>>(15)?) {
            (Some(ms), Some(waveform)) => Some(VoiceInfo { duration_ms: ms.clamp(0, u32::MAX as i64) as u32, waveform }),
            _ => None,
        },
        receipts: counts(row.get(16)?, row.get(17)?, row.get(18)?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, to: Option<&str>, out: bool, status: DeliveryStatus) -> ChatMessage {
        ChatMessage {
            message_id: id.into(),
            sender_id: "me".into(),
            sender_name: "Me".into(),
            recipient_id: to.map(Into::into),
            text: "hi".into(),
            timestamp_epoch: 1,
            hops: 0,
            is_outgoing: out,
            status,
            call: None,
            is_request: false,
            group_id: None,
            voice: None,
            receipts: None,
        }
    }

    #[test]
    fn status_transitions_and_outbox() {
        let s = MessageStore::in_memory();
        assert!(s.insert_message(&msg("m1", Some("bob"), true, DeliveryStatus::Pending)).unwrap());
        assert!(!s.insert_message(&msg("m1", Some("bob"), true, DeliveryStatus::Pending)).unwrap());
        assert_eq!(s.outbox(10).len(), 1);
        assert!(s.set_status("m1", DeliveryStatus::Sent, None));
        // ACK from the wrong peer is ignored
        assert!(!s.set_status("m1", DeliveryStatus::Delivered, Some("mallory")));
        assert!(s.set_status("m1", DeliveryStatus::Delivered, Some("bob")));
        assert!(!s.set_status("m1", DeliveryStatus::Sent, None)); // no downgrade
        assert!(!s.set_status("m1", DeliveryStatus::Failed, None));
        assert!(s.outbox(10).is_empty());
        assert_eq!(s.get_message("m1").unwrap().status, DeliveryStatus::Delivered);
        assert_eq!(s.get_history(Some("bob"), 10).len(), 1);
    }

    #[test]
    fn failed_messages_go_back_in_the_queue_with_a_fresh_count() {
        let s = MessageStore::in_memory();
        s.insert_message(&msg("m1", Some("bob"), true, DeliveryStatus::Pending)).unwrap();
        s.insert_message(&msg("in", Some("me"), false, DeliveryStatus::Delivered)).unwrap();
        s.insert_message(&msg("bc", None, true, DeliveryStatus::Sent)).unwrap();
        s.mark_attempt("m1", 50);
        // Only a failed outgoing direct message can be retried.
        assert!(!s.requeue_failed("m1", 100));
        assert!(s.set_status("m1", DeliveryStatus::Failed, None));
        assert!(s.outbox(10).is_empty());
        assert!(!s.requeue_failed("in", 100) && !s.requeue_failed("bc", 100));
        assert!(s.requeue_failed("m1", 100_000));
        let o = s.outbox(10);
        assert_eq!(o.len(), 1);
        assert_eq!((o[0].attempts, o[0].last_attempt, o[0].timestamp, o[0].queued_at), (0, 0, 1, 100_000));
        assert_eq!(s.get_message("m1").unwrap().status, DeliveryStatus::Pending);
        assert!(!s.requeue_failed("m1", 100_001)); // already queued
    }

    #[test]
    fn a_new_path_makes_queued_messages_due_and_counts_them() {
        let s = MessageStore::in_memory();
        s.insert_message(&msg("m1", Some("bob"), true, DeliveryStatus::Sent)).unwrap();
        s.insert_message(&msg("m2", Some("bob"), true, DeliveryStatus::Pending)).unwrap();
        s.insert_message(&msg("m3", Some("eve"), true, DeliveryStatus::Pending)).unwrap();
        s.insert_message(&msg("m4", Some("bob"), true, DeliveryStatus::Delivered)).unwrap();
        // Nothing sent yet: nothing to bring forward.
        assert!(!s.retry_now("bob"));
        s.mark_attempt("m1", 50);
        s.mark_attempt("m3", 50);
        assert!(s.retry_now("bob"));
        let o = s.outbox(10);
        let last = |id: &str| o.iter().find(|i| i.message_id == id).unwrap().last_attempt;
        assert_eq!((last("m1"), last("m3")), (0, 50));
        assert_eq!(o.iter().find(|i| i.message_id == "m1").unwrap().attempts, 1);
        let counts = s.queued_counts();
        assert_eq!((counts.get("bob"), counts.get("eve"), counts.len()), (Some(&2), Some(&1), 2));
    }

    /// An incoming message from `from` (to me, or to everyone when `dm` is false) at time `ts`.
    fn incoming(id: &str, from: &str, dm: bool, ts: u64, text: &str) -> ChatMessage {
        ChatMessage {
            message_id: id.into(),
            sender_id: from.into(),
            sender_name: from.into(),
            recipient_id: dm.then(|| "me".to_string()),
            text: text.into(),
            timestamp_epoch: ts,
            hops: 1,
            is_outgoing: false,
            status: DeliveryStatus::Delivered,
            call: None,
            is_request: false,
            group_id: None,
            voice: None,
            receipts: None,
        }
    }

    #[test]
    fn deleting_a_group_forgets_its_messages_and_keeps_the_notice() {
        use crate::groups::{Group, Notice, NoticeKind};
        let s = MessageStore::in_memory();
        let bob = "b".repeat(32);
        let make = |name: &str| Group::create(name, &"a".repeat(32), "Me", &[(bob.clone(), "Bob".into())], 100);
        let (gone, kept) = (make("Gone"), make("Kept"));
        for (g, id) in [(&gone, "m1"), (&kept, "m2")] {
            assert!(s.save_group(g));
            let mut m = incoming(id, "bob", false, 10, "hi");
            m.group_id = Some(g.id.clone());
            s.insert_message(&m).unwrap();
        }
        let mut notice =
            Notice { group_id: gone.id.clone(), peer: bob.clone(), kind: NoticeKind::Leave, epoch: 1, pending: true };
        assert!(s.save_notice(&notice));

        assert!(s.delete_group(&gone.id));
        let left = s.load_groups();
        assert_eq!((left.len(), left[0].id.as_str(), left[0].members.len()), (1, kept.id.as_str(), 2));
        assert!(s.group_history(&gone.id, None, 10).is_empty());
        assert_eq!(s.group_history(&kept.id, None, 10).len(), 1);
        assert!(!s.unread_counts().iter().any(|c| c.group_id.as_deref() == Some(gone.id.as_str())));

        assert_eq!(s.load_notices(), vec![notice.clone()]);
        notice.pending = false;
        assert!(s.save_notice(&notice));
        assert_eq!(s.load_notices(), vec![notice.clone()]);
        s.delete_notice(&gone.id, &bob);
        assert!(s.load_notices().is_empty());
    }

    #[test]
    fn groups_are_saved_and_their_messages_kept_apart() {
        let s = MessageStore::in_memory();
        let bob = "b".repeat(32);
        let mut g = crate::groups::Group::create("Team", &"a".repeat(32), "Me", &[(bob.clone(), "Bob".into())], 100);
        g.rotate(200);
        assert!(s.save_group(&g));
        let loaded = s.load_groups();
        assert_eq!(loaded.len(), 1);
        let l = &loaded[0];
        assert_eq!((l.id.as_str(), l.name.as_str(), l.epoch, l.version), (g.id.as_str(), "Team", g.epoch, g.version));
        assert_eq!((l.key, l.prev, l.members.len()), (g.key, g.prev, 2));

        let mut in_group = incoming("g1", "bob", false, 10, "hi team");
        in_group.group_id = Some(g.id.clone());
        s.insert_message(&in_group).unwrap();
        s.insert_message(&incoming("e1", "bob", false, 11, "emergency")).unwrap();
        let history = s.group_history(&g.id, None, 50);
        assert_eq!(history.iter().map(|m| m.message_id.as_str()).collect::<Vec<_>>(), ["g1"]);
        assert_eq!(history[0].group_id.as_deref(), Some(g.id.as_str()));
        let counts = s.unread_counts();
        assert!(counts.iter().any(|c| c.group_id.as_deref() == Some(g.id.as_str()) && c.count == 1));
        assert!(counts.iter().any(|c| c.group_id.is_none() && c.peer_id.is_none() && c.count == 1));
        s.mark_group_seen(&g.id, false);
        assert!(!s.unread_counts().iter().any(|c| c.group_id.is_some()));
        assert!(s.unread_counts().iter().any(|c| c.peer_id.is_none() && c.count == 1));
    }

    #[test]
    fn unread_counts_survive_and_seen_messages_owe_receipts() {
        let s = MessageStore::in_memory();
        let call = |outcome| Some(CallRecord { mode: CallMode::FullDuplex, outcome, duration_secs: 0 });
        s.insert_message(&incoming("d1", "bob", true, 1, "hi")).unwrap();
        s.insert_message(&ChatMessage { call: call(CallOutcome::Missed), ..incoming("c1", "bob", true, 2, "") }).unwrap();
        // Neither a completed call, a message request, nor my own message counts.
        s.insert_message(&ChatMessage { call: call(CallOutcome::Completed), ..incoming("c2", "bob", true, 3, "") }).unwrap();
        s.insert_message(&ChatMessage { is_request: true, ..incoming("r1", "eve", true, 4, "hey") }).unwrap();
        s.insert_message(&msg("o1", Some("bob"), true, DeliveryStatus::Sent)).unwrap();
        s.insert_message(&incoming("b1", "eve", false, 5, "EMERGENCY")).unwrap();
        let mut counts = s.unread_counts();
        counts.sort_by(|a, b| a.peer_id.cmp(&b.peer_id));
        let unread = |peer: Option<&str>, count| crate::UnreadCount { peer_id: peer.map(Into::into), count, group_id: None };
        assert_eq!(counts, vec![unread(None, 1), unread(Some("bob"), 2)]);

        // Seen with receipts on: the message (not the call record) waits for its receipt.
        assert!(s.mark_seen(Some("bob"), true));
        assert!(!s.mark_seen(Some("bob"), true));
        assert_eq!(s.pending_receipts("bob", 10), vec!["d1".to_string()]);
        assert_eq!(s.receipt_peers(), vec!["bob".to_string()]);
        s.receipts_done(&["d1".to_string()]);
        assert!(s.pending_receipts("bob", 10).is_empty() && s.receipt_peers().is_empty());
        assert!(s.mark_seen(None, true));
        assert!(s.unread_counts().is_empty());
        assert!(s.pending_receipts("eve", 10).is_empty(), "broadcasts get no receipts");

        // Receipts off: nothing is owed; turning them off drops what was owed.
        s.insert_message(&incoming("d2", "bob", true, 6, "again")).unwrap();
        s.insert_message(&incoming("d3", "carol", true, 7, "yo")).unwrap();
        assert!(s.mark_seen(Some("bob"), false));
        assert!(s.pending_receipts("bob", 10).is_empty());
        s.mark_seen(Some("carol"), true);
        s.drop_pending_receipts();
        assert!(s.receipt_peers().is_empty());
    }

    #[test]
    fn read_follows_sent_or_delivered_but_not_failed() {
        let s = MessageStore::in_memory();
        s.insert_message(&msg("a", Some("bob"), true, DeliveryStatus::Sent)).unwrap();
        s.insert_message(&msg("b", Some("bob"), true, DeliveryStatus::Delivered)).unwrap();
        s.insert_message(&msg("c", Some("bob"), true, DeliveryStatus::Failed)).unwrap();
        assert!(s.set_status("a", DeliveryStatus::Read, Some("bob")));
        assert!(s.set_status("b", DeliveryStatus::Read, Some("bob")));
        assert!(!s.set_status("c", DeliveryStatus::Read, Some("bob")));
        assert!(!s.set_status("b", DeliveryStatus::Read, Some("eve")), "only the recipient says it read");
        // A late delivery receipt doesn't undo it.
        assert!(!s.set_status("a", DeliveryStatus::Delivered, Some("bob")));
        assert_eq!(s.get_message("a").unwrap().status, DeliveryStatus::Read);
        assert!(s.outbox(10).is_empty());
    }

    #[test]
    fn history_pages_back_jumps_and_searches() {
        let s = MessageStore::in_memory();
        for i in 1..=5u64 {
            s.insert_message(&incoming(&format!("m{i}"), "bob", true, i, &format!("Hello {i}"))).unwrap();
            s.insert_message(&incoming(&format!("b{i}"), "eve", false, i, "broadcast")).unwrap();
        }
        s.insert_message(&incoming("p", "bob", true, 6, "100% sure_thing")).unwrap();
        let ids = |v: Vec<ChatMessage>| v.into_iter().map(|m| m.message_id).collect::<Vec<_>>();
        assert_eq!(ids(s.get_history_before(Some("bob"), "m4", 2)), ["m2", "m3"]);
        assert_eq!(ids(s.get_history_before(Some("bob"), "m1", 10)), Vec::<String>::new());
        assert_eq!(ids(s.get_history_before(None, "b3", 10)), ["b1", "b2"]);
        assert_eq!(ids(s.get_history_from(Some("bob"), "m4", 10)), ["m4", "m5", "p"]);
        assert_eq!(ids(s.get_history_before(Some("bob"), "missing", 10)), Vec::<String>::new());
        // Newest first, case-insensitive, and % and _ are literal.
        assert_eq!(ids(s.search(Some("bob"), "hello", 2)), ["m5", "m4"]);
        assert_eq!(ids(s.search(Some("bob"), "0% s", 10)), ["p"]);
        assert_eq!(ids(s.search(Some("bob"), "e_t", 10)), ["p"]);
        assert!(s.search(Some("bob"), "%", 10).len() == 1 && s.search(Some("bob"), "  ", 10).is_empty());
        assert_eq!(s.search(None, "BROAD", 10).len(), 5);
    }

    #[test]
    fn peer_keys_and_stats() {
        let s = MessageStore::in_memory();
        assert!(s.peer_key("bob").is_none());
        assert!(!s.set_peer_verified("bob", true));
        s.put_peer_key("bob", &[7u8; 32]);
        s.put_peer_key("bob", &[7u8; 32]);
        assert_eq!(s.peer_key("bob"), Some(([7u8; 32], false)));
        assert!(s.set_peer_verified("bob", true));
        assert_eq!(s.peer_key("bob"), Some(([7u8; 32], true)));

        assert_eq!(s.peer_stats("bob"), PeerStats::default());
        let mut m1 = msg("m1", Some("bob"), true, DeliveryStatus::Sent);
        m1.timestamp_epoch = 50;
        s.insert_message(&m1).unwrap();
        let mut m2 = msg("m2", Some("me"), false, DeliveryStatus::Delivered);
        m2.sender_id = "bob".into();
        m2.timestamp_epoch = 40;
        s.insert_message(&m2).unwrap();
        let mut c = msg("c1", Some("bob"), true, DeliveryStatus::Delivered);
        c.call = Some(CallRecord { mode: CallMode::FullDuplex, outcome: CallOutcome::Completed, duration_secs: 5 });
        s.insert_message(&c).unwrap();
        s.insert_message(&msg("b1", None, true, DeliveryStatus::Sent)).unwrap(); // broadcast: excluded
        let st = s.peer_stats("bob");
        assert_eq!(st, PeerStats { first_contact: Some(1), sent: 1, received: 1, calls: 1 });
    }

    #[test]
    fn known_peers_trust_block_and_requests() {
        let s = MessageStore::in_memory();
        s.upsert_known_peer("a", "Alpha", "10.0.0.2", 45001, 100, true);
        s.upsert_known_peer("a", "Alpha2", "", 0, 150, false); // relayed sighting keeps the address
        s.upsert_known_peer("a", "Alpha2", "10.0.0.3", 45002, 200, true);
        s.upsert_known_peer("b", "Bravo", "", 0, 300, true);
        let k = s.get_known_peers();
        assert_eq!(k.len(), 2);
        assert_eq!(k[0].peer_id, "b"); // most recent first
        let a = s.known_peer("a").unwrap();
        assert_eq!((a.display_name.as_str(), a.last_ip.as_str(), a.last_port), ("Alpha2", "10.0.0.3", 45002));
        assert_eq!((a.first_seen_epoch, a.last_seen_epoch, a.connection_count), (100, 200, 2));
        s.touch_known_peer("a", 250);
        s.touch_known_peer("a", 240); // never goes backwards
        assert_eq!(s.known_peer("a").unwrap().last_seen_epoch, 250);

        s.set_peer_trusted("a", true, 0).unwrap();
        assert_eq!(s.get_known_peers()[0].peer_id, "a"); // trusted first
        s.set_peer_blocked("a", true, 0).unwrap();
        let a = s.known_peer("a").unwrap();
        assert!(a.is_blocked && !a.is_trusted);
        // blocking someone never seen creates the row
        s.set_peer_blocked("z", true, 400).unwrap();
        s.mark_request("b", "Bravo", 500);
        assert!(s.known_peer("b").unwrap().has_request);
        s.set_peer_trusted("b", true, 0).unwrap();
        let b = s.known_peer("b").unwrap();
        assert!(b.is_trusted && !b.has_request);
        let (blocked, trusted) = s.load_blocked_and_trusted_sets();
        assert_eq!(blocked, HashSet::from(["a".to_string(), "z".to_string()]));
        assert_eq!(trusted, HashSet::from(["b".to_string()]));

        assert_eq!(s.get_setting("trusted_only"), None);
        s.set_setting("trusted_only", "1");
        s.set_setting("trusted_only", "0");
        assert_eq!(s.get_setting("trusted_only").as_deref(), Some("0"));

        let mut m = msg("r1", Some("me"), false, DeliveryStatus::Delivered);
        m.is_request = true;
        s.insert_message(&m).unwrap();
        assert!(s.message_exists("r1") && !s.message_exists("r2"));
        assert!(s.get_message("r1").unwrap().is_request);
    }

    #[test]
    fn known_peers_keep_their_last_battery_and_ring_status() {
        let s = MessageStore::in_memory();
        s.upsert_known_peer("a", "Alpha", "10.0.0.2", 45001, 100, true);
        let a = s.known_peer("a").unwrap();
        assert_eq!((a.battery_percent, a.sound_mode, a.volume_percent), (255, SoundMode::Unknown, 255));
        s.set_known_status("a", 42, true, 2, 60, 0);
        let a = s.known_peer("a").unwrap();
        assert_eq!((a.battery_percent, a.battery_charging, a.sound_mode, a.volume_percent), (42, true, SoundMode::Vibrate, 60));
        // A sighting without status (over LoRa) keeps what was known.
        s.set_known_status("a", 255, false, 0, 255, 0);
        let a = s.known_peer("a").unwrap();
        assert_eq!((a.battery_percent, a.battery_charging, a.sound_mode, a.volume_percent), (42, true, SoundMode::Vibrate, 60));
        s.set_known_status("a", 41, false, 3, 0, 0);
        let a = s.known_peer("a").unwrap();
        assert_eq!((a.battery_percent, a.battery_charging, a.sound_mode, a.volume_percent), (41, false, SoundMode::Silent, 0));
    }

    #[test]
    fn migrates_known_peers_without_status_columns() {
        let dir = std::env::temp_dir().join(format!("tl-mig-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        {
            let c = Connection::open(dir.join("terralink.db")).unwrap();
            c.execute_batch(
                "CREATE TABLE known_peers (peer_id TEXT PRIMARY KEY, display_name TEXT NOT NULL,
                 last_ip TEXT NOT NULL, last_port INTEGER NOT NULL, first_seen INTEGER NOT NULL,
                 last_seen INTEGER NOT NULL, connection_count INTEGER NOT NULL DEFAULT 1,
                 is_trusted INTEGER NOT NULL DEFAULT 0, is_blocked INTEGER NOT NULL DEFAULT 0,
                 has_request INTEGER NOT NULL DEFAULT 0);
                 INSERT INTO known_peers (peer_id, display_name, last_ip, last_port, first_seen, last_seen)
                 VALUES ('old', 'Old', '10.0.0.9', 45001, 1, 2);",
            )
            .unwrap();
        }
        let s = MessageStore::open(dir.to_str().unwrap()).unwrap();
        let k = s.known_peer("old").unwrap();
        assert_eq!((k.display_name.as_str(), k.battery_percent, k.sound_mode), ("Old", 255, SoundMode::Unknown));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migrates_v1_schema() {
        let dir = std::env::temp_dir().join(format!("tl-mig-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        {
            let c = Connection::open(dir.join("terralink.db")).unwrap();
            c.execute_batch(
                "CREATE TABLE messages (message_id TEXT PRIMARY KEY, sender_id TEXT NOT NULL,
                 sender_name TEXT NOT NULL, recipient_id TEXT, text TEXT NOT NULL,
                 timestamp_epoch INTEGER NOT NULL, hops INTEGER NOT NULL, is_outgoing INTEGER NOT NULL);
                 INSERT INTO messages VALUES ('old','a','A',NULL,'legacy',1,1,0);",
            )
            .unwrap();
        }
        let s = MessageStore::open(dir.to_str().unwrap()).unwrap();
        let h = s.get_history(None, 10);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].status, DeliveryStatus::Sent);
        assert!(s.unread_counts().is_empty(), "old messages count as seen");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deleting_takes_clips_deposits_and_receipts_with_it() {
        let s = MessageStore::in_memory();
        let voice = ChatMessage { voice: Some(VoiceInfo { duration_ms: 1000, waveform: vec![9; 40] }), text: String::new(), ..msg("v", Some("bob"), true, DeliveryStatus::Pending) };
        assert!(s.insert_with_clip(&voice, None, Some(&[1, 2, 3])).unwrap());
        assert_eq!(s.voice_clip("v").as_deref(), Some(&[1u8, 2, 3][..]));
        assert_eq!(s.message("v").unwrap().voice, voice.voice);
        let o = s.outbox(10);
        assert!(o.iter().any(|i| i.message_id == "v" && i.voice && !i.held));
        s.note_deposit("v", "holder", 1);
        s.deposit_answer("holder", &["v".to_string()], true);
        assert_eq!(s.message_info("v").unwrap().holders, 1);
        assert!(s.set_status("v", DeliveryStatus::Held, None));
        assert!(s.outbox(10).iter().any(|i| i.message_id == "v" && i.held), "held still waits for a route");
        assert!(s.set_status("v", DeliveryStatus::Delivered, Some("bob")));
        assert!(s.message_info("v").unwrap().delivered_at.is_some());

        let incoming = ChatMessage { sender_id: "bob".into(), is_outgoing: false, ..msg("in", Some("me"), false, DeliveryStatus::Delivered) };
        let arr = Arrival { link: "Bluetooth".into(), via: None, rssi: Some(-62), from_mailbox: true };
        assert!(s.insert_arrived(&incoming, Some(&arr)).unwrap());
        let info = s.message_info("in").unwrap();
        assert!(info.received_at.is_some() && info.read_at.is_none());
        assert_eq!(info.arrival, arr);
        assert!(s.mark_seen(Some("bob"), true));
        assert!(s.message_info("in").unwrap().read_at.is_some(), "the reader sees when they read it");
        s.owe_ack("bob", "in");
        assert_eq!(s.owed_acks(10), vec![("bob".to_string(), vec!["in".to_string()])]);
        s.insert_message(&msg("other", Some("eve"), true, DeliveryStatus::Sent)).unwrap();

        let gone = s.delete_conversation("bob");
        assert_eq!(gone.len(), 2);
        assert!(s.voice_clip("v").is_none() && s.deposits("v").is_empty() && s.owed_acks(10).is_empty());
        assert!(s.message("other").is_some(), "other chats stay");
        assert!(s.delete_message("other") && !s.delete_message("other"));
    }

    #[test]
    fn the_mailbox_keeps_to_its_limits() {
        let s = MessageStore::in_memory();
        let now = 1_000;
        let kb = |n: usize| vec![7u8; n * 1024];
        assert!(!s.keep_mail("big", "r", "s", &kb(21), now + 60, now), "item too big");
        // Per sender: 100 items.
        for i in 0..MAIL_PER_SENDER {
            assert!(s.keep_mail(&format!("n{i}"), &format!("r{}", i % 5), "s", &[1; 10], now + 60, now));
        }
        assert!(!s.keep_mail("n-over", "r9", "s", &[1; 10], now + 60, now));
        assert!(s.keep_mail("n0", "r0", "s", &[1; 10], now + 60, now), "the same mail again is fine");
        assert_eq!(s.mailbox_usage(now), (100, 5, 1000));
        // Per sender: 1 MB.
        for i in 0..53 {
            assert!(s.keep_mail(&format!("b{i}"), "rb", "t", &kb(19), now + 60, now + 1), "{i}");
        }
        assert!(!s.keep_mail("b-over", "rb", "t", &kb(19), now + 60, now + 1));
        // Per recipient: 200 items, from any number of senders.
        s.clear_mailbox();
        for i in 0..MAIL_PER_RECIPIENT {
            assert!(s.keep_mail(&format!("p{i}"), "popular", &format!("s{}", i % 4), &[1; 10], now + 60, now));
        }
        assert!(!s.keep_mail("p-over", "popular", "s9", &[1; 10], now + 60, now));
        // In total, the oldest make way.
        s.clear_mailbox();
        for i in 0..450 {
            let sender = format!("q{}", i / 50);
            assert!(s.keep_mail(&format!("t{i}"), &format!("r{}", i % 9), &sender, &kb(19), now + 600, now + i as u64));
        }
        let (n, _, bytes) = s.mailbox_usage(now);
        assert!(bytes as i64 <= MAIL_TOTAL_BYTES && n < 450, "{n} items, {bytes} bytes");
        assert!(s.mail_for("r0", now, usize::MAX).iter().all(|m| m.mail_id != "t0"), "oldest dropped");
        assert!(s.mail_for("r8", now, usize::MAX).iter().any(|m| m.mail_id == "t449"));
        // Handed over in batches, taken only by the recipient, and gone at expiry.
        let batch = s.mail_for("r1", now, 48 * 1024);
        assert_eq!(batch.len(), 2);
        let ids: Vec<String> = batch.iter().map(|m| m.mail_id.clone()).collect();
        s.mail_taken("r2", &ids);
        assert_eq!(s.mail_for("r1", now, 48 * 1024)[0].mail_id, ids[0]);
        s.mail_taken("r1", &ids);
        assert_ne!(s.mail_for("r1", now, 48 * 1024)[0].mail_id, ids[0]);
        assert_eq!(s.mailbox_usage(now + 600).0, 0);
        assert!(s.mail_recipients(now + 600).is_empty());
    }

    fn carried(n: u32, src: &str, group: Option<&str>, bytes: usize, expires: u64) -> CarriedRow {
        let mut id = [0; 16];
        id[..4].copy_from_slice(&n.to_be_bytes());
        CarriedRow { id, src: src.into(), group_id: group.map(Into::into), body: Some(vec![7; bytes]), expires, delivered: true }
    }

    #[test]
    fn carried_messages_are_capped_and_emergencies_go_last() {
        let s = MessageStore::in_memory();
        // 10 emergencies first (so the oldest), then 990 group messages from ten people.
        for n in 0..1000u32 {
            let row = match n {
                0..10 => carried(n, "a", None, 100, 5000),
                _ => carried(n, &format!("p{}", n % 10), Some("g"), 100, 5000),
            };
            assert!(s.carry_keep(&row, 10 + u64::from(n)));
            assert!(!s.carry_keep(&row, 10 + u64::from(n)), "known already");
        }
        let list = s.carry_list(2000);
        assert_eq!(list.len(), carry::MAX_ITEMS as usize);
        for (n, id) in list[..10].iter().enumerate() {
            assert_eq!(*id, carried(n as u32, "", None, 0, 0).id, "all emergencies, and first");
        }
        assert_eq!(list[499], carried(999, "", None, 0, 0).id, "the newest group messages");
        // What was dropped is remembered, so it isn't fetched again.
        assert!(s.carry_unknown(&[carried(10, "", None, 0, 0).id]).is_empty());
        assert_eq!(s.carry_unknown(&[carried(5000, "", None, 0, 0).id]).len(), 1);

        // The size counts too.
        let s = MessageStore::in_memory();
        s.carry_keep(&carried(0, "a", None, 100, 5000), 1);
        for n in 1..300 {
            s.carry_keep(&carried(n, &format!("p{}", n % 5), Some("g"), 24 * 1024, 5000), 2);
        }
        let list = s.carry_list(3);
        assert_eq!(list[0], carried(0, "", None, 0, 0).id);
        assert!((list.len() - 1) * 24 * 1024 <= carry::MAX_BYTES as usize && list.len() > 200, "{}", list.len());
    }

    #[test]
    fn one_sender_cannot_fill_the_carried_messages() {
        let s = MessageStore::in_memory();
        s.carry_keep(&carried(9000, "b", None, 10, 5000), 1);
        for n in 0..60 {
            s.carry_keep(&carried(n, "a", None, 10, 5000), 2);
        }
        let list = s.carry_list(3);
        assert_eq!(list.len(), 1 + carry::MAX_BROADCASTS_PER_SOURCE as usize);
        assert!(list.contains(&carried(59, "", None, 0, 0).id) && !list.contains(&carried(0, "", None, 0, 0).id));
    }

    #[test]
    fn carried_messages_expire_but_are_remembered_a_while() {
        let s = MessageStore::in_memory();
        let old = carried(1, "a", None, 10, 1000);
        s.carry_keep(&old, 10);
        assert_eq!(s.carry_get(&[old.id], 100, 999).len(), 1);
        assert!(s.carry_get(&[old.id], 100, 1000).is_empty() && s.carry_list(1000).is_empty());
        s.carry_keep(&carried(2, "a", None, 10, 90_000), 1001);
        assert!(s.carry_unknown(&[old.id]).is_empty(), "another device's copy doesn't bring it back");
        s.carry_keep(&carried(3, "a", None, 10, 90_000), 1000 + carry::CLOCK_SLACK_SECS);
        assert_eq!(s.carry_unknown(&[old.id]).len(), 1);
        // One answer holds as much as fits, and at least one.
        let ids = [carried(2, "", None, 0, 0).id, carried(3, "", None, 0, 0).id];
        assert_eq!((s.carry_get(&ids, 1, 2000).len(), s.carry_get(&ids, 1000, 2000).len()), (1, 2));
    }

    #[test]
    fn carried_group_messages_wait_for_their_key() {
        let s = MessageStore::in_memory();
        let closed = CarriedRow { delivered: false, ..carried(1, "a", Some("g"), 10, 5000) };
        let unkept = CarriedRow { body: None, ..CarriedRow { delivered: false, ..carried(2, "a", Some("g"), 0, 5000) } };
        for r in [&closed, &unkept, &carried(3, "a", Some("g"), 10, 5000), &carried(4, "a", Some("h"), 10, 5000)] {
            s.carry_keep(r, 1);
        }
        assert_eq!(s.carry_unopened("g", 2), vec![closed.clone()]);
        assert_eq!(s.carry_unknown(&[unkept.id]), vec![unkept.id], "can come again, now that it is of use");
        s.carry_opened(&closed.id);
        assert!(s.carry_unopened("g", 2).is_empty());
        s.carry_only_groups(&["h".to_string()]);
        assert_eq!(s.carry_list(2), vec![carried(4, "", None, 0, 0).id]);
        assert!(s.carry_unknown(&[closed.id]).is_empty());
        s.carry_drop(&closed.id);
        assert_eq!(s.carry_unknown(&[closed.id]).len(), 1);
    }

    #[test]
    fn mailbox_answers_are_kept_per_device() {
        let s = MessageStore::in_memory();
        let ids = ["m".to_string()];
        s.note_deposit("m", "a", 5);
        s.note_deposit("m", "b", 6);
        s.deposit_answer("a", &ids, false);
        s.deposit_answer("a", &ids, true);
        s.deposit_answer("b", &ids, true);
        let mut d = s.deposits("m");
        d.sort_by(|x, y| x.0.cmp(&y.0));
        assert_eq!(d, vec![("a".into(), Deposit::Refused, 5), ("b".into(), Deposit::Held, 6)]);
        s.note_deposit("m", "a", 9);
        assert!(s.deposits("m").contains(&("a".into(), Deposit::Waiting, 9)), "asked once more");
    }

    #[test]
    fn earlier_group_keys_open_what_was_on_its_way() {
        let s = MessageStore::in_memory();
        let now = now_secs();
        let id = |c: char| -> String { std::iter::repeat_n(c, 32).collect() };
        let mut g = crate::groups::Group::create("G", &id('a'), "A", &[(id('b'), "B".into())], now);
        let first = g.key;
        assert!(s.save_group(&g));
        assert_eq!(s.old_group_key(&g.id, 1, now), None, "still the current one");
        g.add(&[(id('c'), "C".into())], now);
        assert!(g.epoch == 2 && g.key != first, "a new member can't read what came before");
        s.save_group(&g);
        g.remove(&id('b'), now);
        s.save_group(&g);
        assert_eq!(s.old_group_key(&g.id, 1, now), Some(first), "also after a second change");
        assert_eq!(s.old_group_key(&g.id, 1, now + carry::KEEP_GROUP_SECS), None);
        g.forget_keys();
        s.save_group(&g);
        assert_eq!(s.old_group_key(&g.id, 1, now), None, "out of the group");
    }

    fn to_group(id: &str) -> ChatMessage {
        ChatMessage { group_id: Some("g1".into()), ..msg(id, None, true, DeliveryStatus::Sent) }
    }

    #[test]
    fn group_receipts_count_members_once() {
        let s = MessageStore::in_memory();
        let members = ["bob".to_string(), "eve".to_string()];
        assert!(s.insert_for_group(&to_group("m1"), None, &members).unwrap());
        s.insert_message(&to_group("old")).unwrap();
        let shown = |id: &str| s.message(id).unwrap().receipts.map(|r| (r.members, r.delivered, r.read));
        assert_eq!((shown("m1"), shown("old")), (Some((2, 0, 0)), None));

        let got = |peer: &str, read: bool, at: u64| s.group_receipt("m1", peer, read, at).map(|r| (r.members, r.delivered, r.read));
        assert_eq!(got("mallory", true, 5), None, "not a member then");
        assert_eq!(s.group_receipt("old", "bob", false, 5), None);
        assert_eq!(got("bob", false, 10), Some((2, 1, 0)));
        assert_eq!(got("bob", false, 11), None, "told before");
        // A read receipt that overtook the delivery receipt counts for both.
        assert_eq!(got("eve", true, 12), Some((2, 2, 1)));
        assert_eq!(got("eve", false, 13), None);
        assert_eq!(got("eve", true, 13), None);
        assert_eq!(got("bob", true, 14), Some((2, 2, 2)));
        assert_eq!(shown("m1"), Some((2, 2, 2)));
        s.upsert_known_peer("bob", "Bob", "", 0, 1, true);
        s.set_known_app("bob", "1.2.1");
        let mut rows = s.group_receipts_of("m1");
        rows.sort();
        assert_eq!(
            rows,
            [("bob".into(), Some(10), Some(14), "1.2.1".into()), ("eve".into(), Some(12), Some(12), String::new())]
        );
        // They go with the message.
        assert!(s.delete_message("m1"));
        assert!(s.group_receipts_of("m1").is_empty());
    }

    #[test]
    fn a_database_from_before_group_receipts_opens() {
        let dir = std::env::temp_dir().join(format!("tl-olddb-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.to_string_lossy().into_owned();
        {
            let s = MessageStore::open(&file).unwrap();
            s.insert_message(&to_group("before")).unwrap();
            s.upsert_known_peer("bob", "Bob", "", 0, 1, true);
            // As 1.2.1 left it.
            let conn = s.conn.lock().unwrap();
            conn.execute_batch(
                "DROP TABLE group_receipts; DROP TABLE group_owed; ALTER TABLE known_peers DROP COLUMN app;",
            )
            .unwrap();
        }
        let s = MessageStore::open(&file).unwrap();
        assert_eq!(s.group_history("g1", None, 10).pop().unwrap().receipts, None);
        s.insert_for_group(&to_group("after"), None, &["bob".into()]).unwrap();
        s.set_known_app("bob", "1.2.1");
        assert_eq!(s.group_receipts_of("after"), [("bob".into(), None, None, "1.2.1".into())]);
        assert_eq!(s.group_history("g1", None, 10).len(), 2);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn owed_group_receipts_wait_go_again_and_expire() {
        let s = MessageStore::in_memory();
        for id in ["g1", "g2"] {
            let m = ChatMessage { group_id: Some("team".into()), ..incoming(id, "bob", false, 1, "hi") };
            s.insert_message(&m).unwrap();
            s.owe_group_ack("bob", id, 100);
        }
        assert_eq!(s.group_owed_peers(100), ["bob"]);
        assert_eq!(s.group_owed("bob", false, 16), ["g1", "g2"]);
        assert_eq!(s.group_owed("bob", false, 1), ["g1"]);
        s.group_owed_sent("bob", false, &["g1".into()], 101);
        assert_eq!(s.group_owed("bob", false, 16), ["g2"]);
        // Received once more soon after: not said again. Unless the sender couldn't read it.
        s.owe_group_ack("bob", "g1", 102);
        assert_eq!(s.group_owed("bob", false, 16), ["g2"]);
        s.group_owed_again("bob");
        assert_eq!(s.group_owed("bob", false, 16).len(), 2);

        // Reading them takes the place of what still waits.
        s.group_owed_sent("bob", false, &["g1".into()], 103);
        assert!(s.mark_group_seen("team", true));
        assert_eq!((s.group_owed("bob", false, 16).len(), s.group_owed("bob", true, 64).len()), (0, 2));
        s.group_owed_sent("bob", false, &["g1".into()], 104);
        assert_eq!(s.group_owed("bob", true, 64).len(), 2, "the delivery receipt was on its way meanwhile");
        // Read receipts turned off: they only say delivered.
        s.drop_pending_receipts();
        assert_eq!((s.group_owed("bob", false, 16).len(), s.group_owed("bob", true, 64).len()), (2, 0));
        assert!(!s.mark_group_seen("team", true), "seen already");

        // Sent ones are forgotten after a while, waiting ones after a week.
        s.group_owed_sent("bob", false, &["g1".into(), "g2".into()], 200);
        assert!(s.group_owed_peers(200 + GROUP_SENT_SECS).is_empty());
        s.group_owed_again("bob");
        assert!(s.group_owed_peers(201 + GROUP_SENT_SECS).is_empty());
        s.owe_group_ack("bob", "g1", 1000);
        assert_eq!(s.group_owed_peers(999 + GROUP_OWED_SECS), ["bob"]);
        assert!(s.group_owed_peers(1000 + GROUP_OWED_SECS).is_empty());
        s.owe_group_ack("bob", "g1", 1000);
        s.delete_group_history("team");
        assert!(s.group_owed_peers(1000).is_empty());
    }
}
