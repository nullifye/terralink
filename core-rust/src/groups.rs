//! Group chats: a name, an admin (the creator), members and a shared key.
//!
//! The admin hands the key to each member pairwise, inside Noise sessions
//! (`SecurePayload::Group`). Messages are sealed with the key and flooded through the mesh like
//! the Emergency Channel (`Body::Group`). Adding or removing a member, or a member leaving, moves
//! the group to a new epoch with a new key, so former members can't read what follows and new
//! ones can't read what came before.

use crate::crypto::random_bytes;
use crate::mesh::{GroupControl, GroupMemberWire};

/// Members per group, the admin included.
pub const MAX_MEMBERS: usize = 32;
/// Messages sealed with the previous key are still read this long after a key change (they
/// were in flight).
pub const PREV_KEY_GRACE_SECS: u64 = 600;
const MAX_GROUP_NAME_CHARS: usize = 48;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub id: String,
    pub name: String,
    /// The latest version of the group this member confirmed (admin's bookkeeping).
    pub acked: u32,
}

#[derive(Clone, Debug)]
pub struct Group {
    /// 32 hex digits.
    pub id: String,
    pub name: String,
    pub admin: String,
    pub epoch: u32,
    /// Goes up with every change the admin makes (members, name, key).
    pub version: u32,
    pub key: [u8; 32],
    /// The key before the last change, with its epoch.
    pub prev: Option<(u32, [u8; 32])>,
    /// When the key last changed (epoch seconds).
    pub rotated_at: u64,
    pub created: u64,
    /// This device left, or was removed: history stays, the key is gone.
    pub left: bool,
    /// Everyone in the group, the admin included.
    pub members: Vec<Member>,
}

/// What a `Notice` tells its peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    /// To the admin: this device left the group.
    Leave,
    /// From the admin: the peer was removed, or the group ended.
    Removed,
}

/// Someone left or was removed while the other side may have been away: kept until it was sent.
/// A `Leave` stays afterwards, so an update from before the admin heard of it can't bring the
/// group back, even once it is deleted here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub group_id: String,
    pub peer: String,
    pub kind: NoticeKind,
    /// The group's epoch when it was written. The admin moves to a new one when a member leaves.
    pub epoch: u32,
    /// Not sent yet.
    pub pending: bool,
}

impl Notice {
    /// For a `Leave`: whether an `Update` at `epoch` predates the admin hearing of it. A later
    /// one is a new invitation. Remembers `epoch` if so: the admin may have changed the group
    /// since it was written, and answers the notice by moving past that.
    pub fn refuses(&mut self, epoch: u32) -> bool {
        let old = self.kind == NoticeKind::Leave && (self.pending || epoch <= self.epoch);
        if old {
            self.epoch = self.epoch.max(epoch);
        }
        old
    }

    pub fn control(&self) -> GroupControl {
        let group_id = self.group_id.clone();
        match self.kind {
            NoticeKind::Leave => GroupControl::Leave { group_id },
            NoticeKind::Removed => GroupControl::Removed { group_id },
        }
    }
}

pub fn clean_group_name(name: &str) -> String {
    let s: String = name.chars().filter(|c| !c.is_control()).take(MAX_GROUP_NAME_CHARS).collect();
    let s = s.trim();
    if s.is_empty() {
        "Group".to_string()
    } else {
        s.to_string()
    }
}

impl Group {
    /// A new group created by `admin`, with `members` (the admin is added first).
    pub fn create(name: &str, admin: &str, admin_name: &str, members: &[(String, String)], now: u64) -> Self {
        let mut g = Self {
            id: random_bytes::<16>().iter().map(|b| format!("{b:02x}")).collect(),
            name: clean_group_name(name),
            admin: admin.to_string(),
            epoch: 1,
            version: 1,
            key: random_bytes::<32>(),
            prev: None,
            rotated_at: now,
            created: now,
            left: false,
            members: vec![Member { id: admin.to_string(), name: admin_name.to_string(), acked: 1 }],
        };
        if g.add_members(members) > 0 {
            g.changed();
        }
        g
    }

    pub fn is_member(&self, id: &str) -> bool {
        self.members.iter().any(|m| m.id == id)
    }

    /// Adds members not already in (up to `MAX_MEMBERS`) and moves to a new key, so they can't
    /// read carried messages from before. Returns how many were added.
    pub fn add(&mut self, members: &[(String, String)], now: u64) -> usize {
        let added = self.add_members(members);
        if added > 0 {
            self.rotate(now);
        }
        added
    }

    /// The admin changed the group: members are told again.
    pub fn changed(&mut self) {
        self.version = self.version.wrapping_add(1);
        let (admin, v) = (self.admin.clone(), self.version);
        if let Some(m) = self.members.iter_mut().find(|m| m.id == admin) {
            m.acked = v;
        }
    }

    pub fn rename(&mut self, name: &str) {
        self.name = clean_group_name(name);
        self.changed();
    }

    fn add_members(&mut self, members: &[(String, String)]) -> usize {
        let mut added = 0;
        for (id, name) in members {
            if self.members.len() >= MAX_MEMBERS || self.is_member(id) || !crate::mesh::valid_peer_id(id) {
                continue;
            }
            self.members.push(Member { id: id.clone(), name: crate::mesh::clean_name(name), acked: 0 });
            added += 1;
        }
        added
    }

    /// Removes `id` and moves to a new key. False when it wasn't a member (or is the admin).
    pub fn remove(&mut self, id: &str, now: u64) -> bool {
        if id == self.admin || !self.is_member(id) {
            return false;
        }
        self.members.retain(|m| m.id != id);
        self.rotate(now);
        true
    }

    /// A new epoch and key; the old key stays readable for `PREV_KEY_GRACE_SECS`.
    pub fn rotate(&mut self, now: u64) {
        self.prev = Some((self.epoch, self.key));
        self.epoch = self.epoch.wrapping_add(1);
        self.key = random_bytes::<32>();
        self.rotated_at = now;
        self.changed();
    }

    /// The key for `epoch`, if this device holds it (and, for the previous one, still within grace).
    pub fn key_for(&self, epoch: u32, now: u64) -> Option<[u8; 32]> {
        if self.left {
            return None;
        }
        if epoch == self.epoch {
            return Some(self.key);
        }
        match self.prev {
            Some((e, k)) if e == epoch && now.saturating_sub(self.rotated_at) < PREV_KEY_GRACE_SECS => Some(k),
            _ => None,
        }
    }

    /// The admin's `Update` describing the group now.
    pub fn update(&self) -> GroupControl {
        GroupControl::Update {
            group_id: self.id.clone(),
            name: self.name.clone(),
            admin: self.admin.clone(),
            epoch: self.epoch,
            version: self.version,
            key: self.key.to_vec(),
            members: self.members.iter().map(|m| GroupMemberWire { id: m.id.clone(), name: m.name.clone() }).collect(),
        }
    }

    /// Members (other than `me`) that haven't confirmed the current version.
    pub fn unacked(&self, me: &str) -> Vec<String> {
        self.members.iter().filter(|m| m.id != me && m.acked < self.version).map(|m| m.id.clone()).collect()
    }

    /// Applies an `Update` from the admin to a group this device already has. Returns false when
    /// it is stale (an older version or epoch, or not from the admin).
    #[allow(clippy::too_many_arguments)]
    pub fn apply_update(
        &mut self,
        from: &str,
        name: &str,
        epoch: u32,
        version: u32,
        key: [u8; 32],
        members: &[GroupMemberWire],
        now: u64,
    ) -> bool {
        if from != self.admin || epoch < self.epoch || version <= self.version {
            return false;
        }
        self.version = version;
        if epoch > self.epoch {
            self.prev = Some((self.epoch, self.key));
            self.rotated_at = now;
        }
        self.epoch = epoch;
        self.key = key;
        self.name = clean_group_name(name);
        self.left = false;
        self.members = members
            .iter()
            .filter(|m| crate::mesh::valid_peer_id(&m.id))
            .take(MAX_MEMBERS)
            .map(|m| Member { id: m.id.clone(), name: crate::mesh::clean_name(&m.name), acked: 0 })
            .collect();
        true
    }

    /// A group first heard of in an `Update` from its admin.
    #[allow(clippy::too_many_arguments)]
    pub fn from_update(
        id: &str,
        admin: &str,
        name: &str,
        epoch: u32,
        version: u32,
        key: [u8; 32],
        members: &[GroupMemberWire],
        now: u64,
    ) -> Self {
        let mut g = Self {
            id: id.to_string(),
            name: String::new(),
            admin: admin.to_string(),
            epoch,
            version: 0,
            key,
            prev: None,
            rotated_at: now,
            created: now,
            left: false,
            members: Vec::new(),
        };
        g.apply_update(admin, name, epoch, version, key, members, now);
        g
    }

    /// This device left or was removed: keep the history, forget the keys.
    pub fn forget_keys(&mut self) {
        self.left = true;
        self.key = [0; 32];
        self.prev = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(c: char) -> String {
        std::iter::repeat_n(c, 32).collect()
    }

    #[test]
    fn removing_a_member_changes_the_key_and_keeps_the_old_one_briefly() {
        let mut g = Group::create("Hikers", &id('a'), "A", &[(id('b'), "B".into()), (id('c'), "C".into())], 1000);
        assert_eq!(g.members.len(), 3);
        assert_eq!(g.unacked(&id('a')), vec![id('b'), id('c')]);
        let old = g.key;
        assert!(g.remove(&id('c'), 2000));
        assert!(!g.is_member(&id('c')));
        assert_eq!(g.epoch, 2);
        assert_ne!(g.key, old);
        assert_eq!(g.key_for(1, 2000 + PREV_KEY_GRACE_SECS - 1), Some(old));
        assert_eq!(g.key_for(1, 2000 + PREV_KEY_GRACE_SECS), None);
        assert!(!g.remove(&id('a'), 2001), "the admin can't be removed");
    }

    #[test]
    fn updates_only_come_from_the_admin_and_never_go_back() {
        let g0 = Group::create("Team", &id('a'), "A", &[(id('b'), "B".into())], 10);
        let GroupControl::Update { members, .. } = g0.update() else { panic!() };
        let mut g = Group::from_update(&g0.id, &id('a'), "Team", 1, 1, g0.key, &members, 10);
        assert!(!g.apply_update(&id('b'), "Hacked", 5, 9, [9; 32], &members, 11));
        assert!(g.apply_update(&id('a'), "Team 2", 2, 2, [7; 32], &members, 12));
        assert!(!g.apply_update(&id('a'), "Old", 1, 3, g0.key, &members, 13));
        assert!(!g.apply_update(&id('a'), "Same", 2, 2, [7; 32], &members, 14));
        assert_eq!((g.name.as_str(), g.epoch, g.key_for(1, 13)), ("Team 2", 2, Some(g0.key)));
    }

    #[test]
    fn leaving_refuses_what_the_admin_sent_before_hearing_of_it() {
        let mut n = Notice { group_id: "g".into(), peer: id('a'), kind: NoticeKind::Leave, epoch: 1, pending: true };
        // Someone else was removed meanwhile, so the admin is at 3.
        assert!(n.refuses(3));
        n.pending = false;
        assert!(n.refuses(3) && !n.refuses(4), "4 is a new invitation");
        n.kind = NoticeKind::Removed;
        assert!(!n.refuses(1));
    }

    #[test]
    fn groups_are_capped() {
        let many: Vec<(String, String)> =
            (0..40).map(|i| (format!("{:032x}", i + 1), format!("P{i}"))).collect();
        let g = Group::create("Big", &id('a'), "A", &many, 1);
        assert_eq!(g.members.len(), MAX_MEMBERS);
    }
}
