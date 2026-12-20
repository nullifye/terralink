//! Broadcasts and group messages carried to devices that were out of reach (1.2.0).

use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use terralink_core::{
    AlertState, CallMode, CallState, ChatMessage, DeliveryStatus, GroupInfo, GroupReceipts, LoudAlert, Node, NodeConfig, NodeEventHandler, PeerInfo,
};

#[derive(Default)]
struct Recorder {
    messages: Mutex<Vec<ChatMessage>>,
    groups: Mutex<Vec<GroupInfo>>,
}

impl Recorder {
    fn count(&self, id: &str) -> usize {
        self.messages.lock().unwrap().iter().filter(|m| m.message_id == id).count()
    }
    fn got(&self, id: &str) -> bool {
        self.count(id) > 0
    }
    fn members(&self, gid: &str) -> usize {
        self.groups.lock().unwrap().iter().rev().find(|g| g.group_id == gid).map_or(0, |g| g.members.len())
    }
}

impl NodeEventHandler for Recorder {
    fn on_peer_upserted(&self, _: PeerInfo) {}
    fn on_peer_lost(&self, _: String) {}
    fn on_message_received(&self, message: ChatMessage) {
        self.messages.lock().unwrap().push(message);
    }
    fn on_message_status(&self, _: String, _: DeliveryStatus) {}
    fn on_group_receipts(&self, _: String, _: GroupReceipts) {}
    fn on_call_state_changed(&self, _: String, _: CallState, _: CallMode, _: Option<String>) {}
    fn on_remote_ptt(&self, _: String, _: bool) {}
    fn on_call_participants(&self, _: Vec<String>) {}
    fn on_group_updated(&self, group: GroupInfo) {
        self.groups.lock().unwrap().push(group);
    }
    fn on_group_removed(&self, _: String) {}
    fn on_alert(&self, _: LoudAlert) {}
    fn on_ring_state(&self, _: String, _: AlertState) {}
    fn on_sos_changed(&self) {}
}

/// A device that can go away and come back with its data.
struct Device {
    name: String,
    dir: String,
    app: &'static str,
    node: Option<Node>,
    rec: Arc<Recorder>,
}

impl Device {
    fn new(name: &str) -> Self {
        Self::on(name, "1.2.0")
    }
    fn on(name: &str, app: &'static str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("tl-carry-{name}-{nanos:x}-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
        let mut d =
            Self { name: name.into(), dir: dir.to_string_lossy().into_owned(), app, node: None, rec: Arc::new(Recorder::default()) };
        d.back();
        d
    }
    fn back(&mut self) {
        let config = NodeConfig {
            display_name: self.name.clone(),
            storage_dir: self.dir.clone(),
            listen_port: 0,
            beacon_interval_secs: 2,
            enable_discovery: false,
            device_brand: "Brand".into(),
            device_model: "M1".into(),
            os_version: "TestOS 1".into(),
            app_version: self.app.into(),
        };
        self.node = Some(Node::start(config, self.rec.clone()).expect("node start"));
    }
    fn away(&mut self) {
        self.n().stop();
        self.node = None;
    }
    fn n(&self) -> &Node {
        self.node.as_ref().unwrap()
    }
    fn id(&self) -> String {
        self.n().peer_id().to_string()
    }
    fn hops(&self, id: &str) -> Option<u8> {
        self.n().list_peers().into_iter().find(|p| p.peer_id == id).map(|p| p.hop_count)
    }
    fn gets(&self, what: &str, id: &str) {
        wait_until(&format!("{} gets {what}", self.name), 5, || self.rec.got(id));
    }
}

fn wait_until(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(secs) {
        if f() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for: {what}");
}

fn meet(a: &Device, b: &Device) {
    a.n().register_external_peer("127.0.0.1", b.n().port()).unwrap();
    let (ia, ib) = (a.id(), b.id());
    wait_until(&format!("{} meets {}", a.name, b.name), 15, || a.hops(&ib) == Some(1) && b.hops(&ia) == Some(1));
}

/// A group of `a` with `others`, all in reach of it.
fn group(a: &Device, others: &[&Device]) -> String {
    let ids: Vec<String> = others.iter().map(|d| d.id()).collect();
    for id in &ids {
        a.n().set_peer_trusted(id, true).unwrap();
    }
    let gid = a.n().create_group("Walkers", &ids).unwrap().group_id;
    for d in others {
        wait_until("member joins", 15, || d.rec.members(&gid) == ids.len() + 1);
    }
    gid
}

#[test]
fn someone_walking_over_brings_the_emergency_broadcasts() {
    let (mut a, mut b) = (Device::new("CarA"), Device::new("CarB"));
    // Elsewhere: C and D, who reach each other only.
    let (c, d) = (Device::new("CarC"), Device::new("CarD"));
    meet(&a, &b);
    meet(&c, &d);
    let first = a.n().send_broadcast_message("Bridge is out").unwrap();
    let own = b.n().send_broadcast_message("Heading north").unwrap();
    b.gets("the first", &first);
    let sent = b.n().history(None, 10).iter().find(|m| m.message_id == first).unwrap().timestamp_epoch;
    a.away();
    thread::sleep(Duration::from_millis(1500));

    meet(&b, &c);
    for dev in [&c, &d] {
        dev.gets("the first", &first);
        dev.gets("B's own", &own);
        let m = dev.n().history(None, 10).into_iter().find(|m| m.message_id == first).unwrap();
        assert_eq!((m.timestamp_epoch, m.sender_name.as_str(), m.text.as_str()), (sent, "CarA", "Bridge is out"), "its own time");
        assert!(dev.n().message_info(&first).unwrap().from_mailbox);
    }

    // C deletes it, B goes round again: it doesn't come back.
    assert!(c.n().delete_message(&first));
    b.away();
    wait_until("B has left", 15, || c.hops(&d.id()) == Some(1) && c.n().list_peers().len() == 1);
    b.back();
    meet(&b, &c);
    let live = c.n().send_broadcast_message("Thanks").unwrap();
    b.gets("a live one", &live);
    thread::sleep(Duration::from_secs(3));
    assert_eq!((c.rec.count(&first), d.rec.count(&first), b.rec.count(&first)), (1, 1, 1), "once each");
    assert!(c.n().history(None, 10).iter().all(|m| m.message_id != first));
}

#[test]
fn a_device_on_1_1_0_keeps_its_link() {
    let (b, old) = (Device::new("MixB"), Device::on("MixOld", "1.1.0"));
    let before = b.n().send_broadcast_message("Before you came").unwrap();
    meet(&old, &b);
    thread::sleep(Duration::from_secs(5));
    assert!(!old.rec.got(&before), "nothing carried to an older version");
    let live = b.n().send_broadcast_message("Live").unwrap();
    old.gets("a live one", &live);
    let back = old.n().send_broadcast_message("Hello").unwrap();
    b.gets("the answer", &back);
    assert_eq!((b.hops(&old.id()), old.hops(&b.id())), (Some(1), Some(1)));
}

#[test]
fn a_member_who_was_away_gets_the_group_messages_from_another() {
    let (mut a, b, mut c) = (Device::new("GrpA"), Device::new("GrpB"), Device::new("GrpC"));
    meet(&b, &a);
    meet(&c, &a);
    let gid = group(&a, &[&b, &c]);
    c.away();
    wait_until("C is away", 15, || a.n().list_peers().len() == 1);
    let text = a.n().send_group_message(&gid, "Meet at six").unwrap();
    let pcm: Vec<i16> = (0..16_000 * 20).map(|i| ((i as f32 * 0.09).sin() * 9000.0) as i16).collect();
    let voice = a.n().send_group_voice_message(&gid, &pcm).unwrap().message_id;
    wait_until("B has both", 15, || b.rec.got(&text) && b.rec.got(&voice));
    a.away();
    c.back();
    meet(&c, &b);
    c.gets("the text", &text);
    wait_until("C gets the voice message", 10, || c.rec.got(&voice));
    assert_eq!(c.n().voice_clip(&voice).unwrap().len(), 20 * 16_000);
    assert_eq!(c.n().group_history(&gid, None, 10).len(), 2);
    assert!(c.n().message_info(&text).unwrap().from_mailbox);
}

#[test]
fn group_messages_open_across_a_key_change_and_only_for_those_in_it() {
    let (mut a, b) = (Device::new("KeyA"), Device::new("KeyB"));
    let (mut c, d) = (Device::new("KeyC"), Device::new("KeyD"));
    for x in [&b, &c, &d] {
        meet(x, &a);
    }
    meet(&d, &b);
    let gid = group(&a, &[&b, &c]);
    c.away();
    wait_until("C is away", 15, || a.n().list_peers().len() == 2);
    let before = a.n().send_group_message(&gid, "Before D").unwrap();
    b.gets("the first", &before);
    a.n().set_peer_trusted(&d.id(), true).unwrap();
    a.n().add_group_members(&gid, &[d.id()]).unwrap();
    wait_until("D joins and B knows", 15, || d.rec.members(&gid) == 4 && b.rec.members(&gid) == 4);
    let after = a.n().send_group_message(&gid, "Welcome D").unwrap();
    b.gets("the second", &after);
    d.gets("the second", &after);
    a.away();

    // C meets B, who can't give it the new key: the message under it has to wait.
    c.back();
    meet(&c, &b);
    c.gets("the first", &before);
    thread::sleep(Duration::from_secs(3));
    assert!(!c.rec.got(&after));
    // The admin is back: the key comes, and opens what waited.
    a.back();
    meet(&a, &c);
    wait_until("C opens the second", 15, || c.rec.got(&after));
    assert_eq!((c.rec.count(&before), c.rec.count(&after)), (1, 1));
    assert!(!d.rec.got(&before), "D wasn't in the group then");
}

#[test]
fn outsiders_carry_group_messages_unless_told_not_to() {
    let mut a = Device::new("OutA");
    let (mut yes, mut no) = (Device::new("OutYes"), Device::new("OutNo"));
    let mut c = Device::new("OutC");
    no.n().set_mailbox_enabled(false);
    for x in [&yes, &no, &c] {
        meet(x, &a);
    }
    let gid = group(&a, &[&c]);
    c.away();
    wait_until("C is away", 15, || a.n().list_peers().len() == 2);
    let m = a.n().send_group_message(&gid, "Carry me").unwrap();
    thread::sleep(Duration::from_secs(1));
    a.away();
    c.back();
    meet(&c, &no);
    thread::sleep(Duration::from_secs(3));
    assert!(!c.rec.got(&m), "the setting is off there");
    no.away();
    meet(&c, &yes);
    c.gets("it from the other", &m);
    assert!(yes.rec.messages.lock().unwrap().is_empty(), "who can't read it");
    yes.away();
}

#[test]
fn an_sos_is_left_with_others_at_once() {
    let (a, b, mut c) = (Device::new("SosA"), Device::new("SosB"), Device::new("SosC"));
    meet(&b, &a);
    meet(&c, &a);
    let cid = c.id();
    a.n().set_peer_trusted(&cid, true).unwrap();
    let hello = a.n().send_direct_message(&cid, "hello").unwrap();
    c.gets("hello", &hello);
    c.away();
    wait_until("C is away", 15, || a.hops(&cid).is_none());
    let chat = a.n().send_direct_message(&cid, "no hurry").unwrap();
    a.n().send_sos(None).unwrap();
    wait_until("B holds the SOS", 5, || b.n().mailbox_usage().messages == 1);
    thread::sleep(Duration::from_millis(500));
    let held: Vec<(String, DeliveryStatus)> = a.n().history(Some(&cid), 10).into_iter().map(|m| (m.message_id, m.status)).collect();
    assert!(held.contains(&(chat, DeliveryStatus::Pending)), "an ordinary message still waits a minute");
    assert_eq!(held.last().unwrap().1, DeliveryStatus::Held);
}

#[test]
fn a_device_switched_off_and_on_again_gets_what_it_missed() {
    let (a, mut c) = (Device::new("OffA"), Device::new("OffC"));
    meet(&c, &a);
    let gid = group(&a, &[&c]);
    // Beats this far apart (Eco mode) can't be what helps.
    a.n().set_beacon_interval(30);
    let early = a.n().send_group_message(&gid, "Both here").unwrap();
    c.gets("it live", &early);
    let cid = c.id();
    for round in 0..3 {
        c.away();
        wait_until("A hears it leave", 5, || a.hops(&cid).is_none());
        let m = a.n().send_group_message(&gid, &format!("While you were off {round}")).unwrap();
        let b = a.n().send_broadcast_message(&format!("Alarm {round}")).unwrap();
        c.back();
        meet(&c, &a);
        c.gets("the group message", &m);
        c.gets("the broadcast", &b);
    }
}
