//! SQLite (WAL) chat persistence with a hard 1 MiB page cache and an outbox for
//! store-and-forward delivery of direct messages.

use crate::{CallMode, CallOutcome, CallRecord, ChatMessage, DeliveryStatus, TerraLinkError};
use rusqlite::{params, Connection};
use std::{path::Path, sync::Mutex};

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
}

fn status_to_i64(s: DeliveryStatus) -> i64 {
    match s {
        DeliveryStatus::Pending => 0,
        DeliveryStatus::Sent => 1,
        DeliveryStatus::Delivered => 2,
        DeliveryStatus::Failed => 3,
    }
}

fn status_from_i64(v: i64) -> DeliveryStatus {
    match v {
        0 => DeliveryStatus::Pending,
        2 => DeliveryStatus::Delivered,
        3 => DeliveryStatus::Failed,
        _ => DeliveryStatus::Sent,
    }
}

const SELECT_COLS: &str = "message_id, sender_id, sender_name, recipient_id, text, timestamp_epoch, hops, \
     is_outgoing, status, call_mode, call_outcome, call_secs";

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
        conn.execute_batch(
            "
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

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Returns true when the message was new.
    pub fn insert_message(&self, msg: &ChatMessage) -> Result<bool, TerraLinkError> {
        let conn = self.conn.lock().map_err(|_| TerraLinkError::StorageFailure)?;
        let n = conn
            .execute(
                "INSERT OR IGNORE INTO messages
                 (message_id, sender_id, sender_name, recipient_id, text, timestamp_epoch, hops, is_outgoing, status,
                  call_mode, call_outcome, call_secs)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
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
                ],
            )
            .map_err(|_| TerraLinkError::StorageFailure)?;
        Ok(n > 0)
    }

    /// Forward-only status transitions (Pending → Sent → Delivered; Pending/Sent → Failed).
    /// When `recipient` is given, only that recipient's message can be updated
    /// (an ACK must come from the peer it was addressed to). Returns true if changed.
    pub fn set_status(&self, message_id: &str, status: DeliveryStatus, recipient: Option<&str>) -> bool {
        let Ok(conn) = self.conn.lock() else { return false };
        let new = status_to_i64(status);
        let sql = match status {
            DeliveryStatus::Failed => {
                "UPDATE messages SET status = ?1 WHERE message_id = ?2 AND is_outgoing = 1
                 AND status IN (0, 1) AND (?3 IS NULL OR recipient_id = ?3)"
            }
            _ => {
                "UPDATE messages SET status = ?1 WHERE message_id = ?2 AND is_outgoing = 1
                 AND status < ?1 AND status != 3 AND (?3 IS NULL OR recipient_id = ?3)"
            }
        };
        conn.execute(sql, params![new, message_id, recipient])
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    pub fn outbox(&self, limit: u32) -> Vec<OutboxItem> {
        let Ok(conn) = self.conn.lock() else { return Vec::new() };
        let Ok(mut stmt) = conn.prepare(
            "SELECT message_id, recipient_id, sender_name, text, timestamp_epoch, attempts, last_attempt
             FROM messages
             WHERE is_outgoing = 1 AND status IN (0, 1) AND recipient_id IS NOT NULL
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
            })
        });
        match rows {
            Ok(rows) => rows.flatten().collect(),
            Err(_) => Vec::new(),
        }
    }

    pub fn mark_attempt(&self, message_id: &str, now: u64) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "UPDATE messages SET attempts = attempts + 1, last_attempt = ?2 WHERE message_id = ?1",
                params![message_id, now as i64],
            );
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
                    "SELECT {SELECT_COLS} FROM messages WHERE recipient_id IS NULL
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
        let _ = std::fs::remove_dir_all(dir);
    }
}
