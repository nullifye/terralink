//! Many devices close together: how many copies a message makes, how much the routing updates
//! weigh, and that everything still arrives. Run with `--nocapture` to see the numbers.

use std::{
    collections::HashSet,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use terralink_core::{
    AlertState, CallMode, CallState, ChatMessage, DeliveryStatus, GroupInfo, GroupReceipts, LoudAlert, Node, NodeConfig, NodeEventHandler, PeerInfo,
};

#[derive(Default)]
struct Inbox(Mutex<Vec<String>>);

impl Inbox {
    fn count(&self, id: &str) -> usize {
        self.0.lock().unwrap().iter().filter(|m| *m == id).count()
    }
}

impl NodeEventHandler for Inbox {
    fn on_peer_upserted(&self, _peer: PeerInfo) {}
    fn on_peer_lost(&self, _peer_id: String) {}
    fn on_message_received(&self, message: ChatMessage) {
        self.0.lock().unwrap().push(message.message_id);
    }
    fn on_message_status(&self, _id: String, _status: DeliveryStatus) {}
    fn on_group_receipts(&self, _id: String, _receipts: GroupReceipts) {}
    fn on_call_state_changed(&self, _peer: String, _state: CallState, _mode: CallMode, _group_id: Option<String>) {}
    fn on_remote_ptt(&self, _peer: String, _talking: bool) {}
    fn on_call_participants(&self, _participants: Vec<String>) {}
    fn on_group_updated(&self, _group: GroupInfo) {}
    fn on_group_removed(&self, _group_id: String) {}
    fn on_alert(&self, _alert: LoudAlert) {}
    fn on_ring_state(&self, _peer_id: String, _state: AlertState) {}
    fn on_sos_changed(&self) {}
}

struct Device {
    node: Node,
    inbox: Arc<Inbox>,
}

const BEAT: Duration = Duration::from_secs(2);

fn device(name: &str, app: &str) -> Device {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("tl-crowd-{}-{nanos:x}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let inbox = Arc::new(Inbox::default());
    let node = Node::start(
        NodeConfig {
            display_name: name.into(),
            storage_dir: dir.to_string_lossy().into(),
            listen_port: 0,
            beacon_interval_secs: BEAT.as_secs() as u32,
            enable_discovery: false,
            device_brand: "Brand".into(),
            device_model: "Model 10".into(),
            os_version: "Android 17".into(),
            app_version: app.into(),
        },
        inbox.clone(),
    )
    .expect("node start");
    Device { node, inbox }
}

fn connect(a: &Device, b: &Device) {
    b.node.register_external_peer("127.0.0.1", a.node.port()).unwrap();
}

fn connect_all(room: &[Device]) {
    for (i, a) in room.iter().enumerate() {
        for b in &room[i + 1..] {
            connect(a, b);
        }
    }
}

fn wait_until(what: &str, timeout: Duration, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < timeout, "timed out waiting for: {what}");
        thread::sleep(Duration::from_millis(50));
    }
}

fn direct_count(d: &Device) -> usize {
    d.node.list_peers().iter().filter(|p| p.hop_count == 1).count()
}

/// Everyone knows everyone directly, and the routing updates have settled.
fn settle_room(room: &[Device]) {
    wait_until("everyone connected", Duration::from_secs(30), || room.iter().all(|d| direct_count(d) == room.len() - 1));
    thread::sleep(BEAT * 3);
}

/// (flood copies, routing update bytes, dropped frames) of the whole room.
fn traffic(room: &[Device]) -> (u64, u64, u64) {
    room.iter().map(|d| d.node.traffic()).fold((0, 0, 0), |t, n| (t.0 + n.0, t.1 + n.1, t.2 + n.2))
}

#[test]
fn a_room_of_twenty() {
    const N: usize = 20;
    const MESSAGES: u64 = 5;
    let room: Vec<Device> = (0..N).map(|i| device(&format!("Room {i:02}"), env!("CARGO_PKG_VERSION"))).collect();
    connect_all(&room);
    settle_room(&room);

    // Routing updates of a room where nothing changes, over the 12 beats in which each whole list
    // goes out once. First let the news of everyone joining die down.
    thread::sleep(BEAT * 4);
    let (from, t) = (traffic(&room).1, Instant::now());
    thread::sleep(BEAT * 12);
    let beats = t.elapsed().as_secs_f64() / BEAT.as_secs_f64();
    let per_beat = (traffic(&room).1 - from) as f64 / beats;

    let before = traffic(&room);
    let ids: Vec<String> =
        (0..MESSAGES as usize).map(|i| room[i * 3].node.send_broadcast_message(&format!("Emergency {i}")).unwrap()).collect();
    wait_until("everyone has every broadcast", Duration::from_secs(20), || {
        ids.iter().enumerate().all(|(m, id)| room.iter().enumerate().all(|(i, d)| i == m * 3 || d.inbox.count(id) >= 1))
    });
    thread::sleep(Duration::from_millis(1500)); // late copies
    for (m, id) in ids.iter().enumerate() {
        for (i, d) in room.iter().enumerate().filter(|(i, _)| *i != m * 3) {
            assert_eq!(d.inbox.count(id), 1, "device {i}, broadcast {m}");
        }
    }
    let after = traffic(&room);
    let copies = (after.0 - before.0) as f64 / MESSAGES as f64;
    println!("{N} devices: {copies} copies per broadcast, {per_beat:.0} bytes of routing updates per beat, {} dropped", after.2);
    assert_eq!(after.2, 0, "no link overflowed");
    // Passed on to everyone by everyone it was 361 copies, with 545,000 bytes of updates.
    assert!(copies <= 80.0, "{copies} copies");
    assert!(per_beat <= 109_000.0, "{per_beat} bytes");
}

#[test]
fn older_and_newer_devices_share_a_room() {
    let room: Vec<Device> = (0..8).map(|i| device(&format!("Mixed {i}"), if i % 2 == 0 { "1.1.0" } else { "1.2.0" })).collect();
    connect_all(&room);
    settle_room(&room);
    // Someone only device 0 reaches: everyone hears of it, whatever they run.
    let far = device("Behind", "1.1.0");
    connect(&room[0], &far);
    wait_until("everyone reaches the one behind", Duration::from_secs(15), || {
        room[1..].iter().all(|d| d.node.list_peers().iter().any(|p| p.peer_id == far.node.peer_id() && p.hop_count == 2))
    });
    let ids = [room[2].node.send_broadcast_message("From an older one").unwrap(), room[3].node.send_broadcast_message("From a newer one").unwrap()];
    wait_until("both reach everyone", Duration::from_secs(10), || {
        ids.iter().enumerate().all(|(m, id)| {
            far.inbox.count(id) == 1 && room.iter().enumerate().all(|(i, d)| i == m + 2 || d.inbox.count(id) == 1)
        })
    });
    thread::sleep(BEAT * 2);
    assert!(room.iter().all(|d| direct_count(d) >= room.len() - 1), "nobody closed a link");
}

#[test]
fn another_route_takes_over_when_a_device_leaves() {
    let v: Vec<Device> = ["Near", "First", "Second", "Far"].iter().map(|n| device(n, "1.2.0")).collect();
    for (i, j) in [(0, 1), (0, 2), (1, 3), (2, 3)] {
        connect(&v[i], &v[j]);
    }
    let far = v[3].node.peer_id().to_string();
    let reaches = || v[0].node.list_peers().iter().any(|p| p.peer_id == far && p.hop_count == 2);
    wait_until("the far one is in reach", Duration::from_secs(15), reaches);
    thread::sleep(BEAT * 3); // only small updates by now
    v[1].node.stop();
    thread::sleep(Duration::from_millis(300));
    wait_until("the other route", BEAT * 2, reaches);
    let id = v[0].node.send_broadcast_message("Still there?").unwrap();
    wait_until("it arrives", Duration::from_secs(5), || v[3].inbox.count(&id) == 1);
}

#[test]
fn a_line_of_groups_five_hops_long() {
    // Six groups of three; each device reaches its own group and the next ones.
    const GROUPS: usize = 6;
    const SIZE: usize = 3;
    const MESSAGES: usize = 8;
    let line: Vec<Device> =
        (0..GROUPS * SIZE).map(|i| device(&format!("Line {i:02}"), env!("CARGO_PKG_VERSION"))).collect();
    for i in 0..line.len() {
        for j in i + 1..line.len() {
            if j / SIZE - i / SIZE <= 1 {
                connect(&line[i], &line[j]);
            }
        }
    }
    let far: HashSet<usize> = ((GROUPS - 1) * SIZE..GROUPS * SIZE).collect();
    let first = line[0].node.peer_id().to_string();
    wait_until("the far end hears of the first", Duration::from_secs(60), || {
        far.iter().all(|&i| line[i].node.list_peers().iter().any(|p| p.peer_id == first && p.hop_count == 5))
    });
    thread::sleep(BEAT * 2);

    // Two devices on the way leave just as the messages go out.
    let before = traffic(&line);
    let mut ids = Vec::new();
    for m in 0..MESSAGES {
        if m == 2 {
            line[SIZE * 2].node.stop();
            line[SIZE * 3 + 1].node.stop();
        }
        ids.push(line[0].node.send_broadcast_message(&format!("Emergency {m}")).unwrap());
    }
    let got = || far.iter().map(|&i| ids.iter().filter(|id| line[i].inbox.count(id) > 0).count()).sum::<usize>();
    let all = far.len() * MESSAGES;
    let t = Instant::now();
    while got() < all && t.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(50));
    }
    let share = got() as f64 / all as f64;
    let copies = (traffic(&line).0 - before.0) as f64 / MESSAGES as f64;
    println!("five hops: {:.0} % arrived, {copies} copies per broadcast among {} devices", share * 100.0, line.len());
    assert!(share >= 0.85, "only {:.0} % arrived", share * 100.0);
}

#[test]
fn receipts_of_a_group_of_twenty() {
    const N: usize = 20;
    let room: Vec<Device> = (0..N).map(|i| device(&format!("Member {i:02}"), "1.3.0")).collect();
    connect_all(&room);
    settle_room(&room);
    let admin = &room[0].node;
    let ids: Vec<String> = room[1..].iter().map(|d| d.node.peer_id().to_string()).collect();
    for id in &ids {
        admin.set_peer_trusted(id, true).unwrap();
    }
    let gid = admin.create_group("Everyone", &ids).unwrap().group_id;
    wait_until("everyone joins", Duration::from_secs(30), || {
        room.iter().all(|d| d.node.group_info(&gid).is_some_and(|g| g.members.len() == N))
    });
    thread::sleep(BEAT * 2);

    let packets = || room.iter().map(|d| d.node.direct_copies()).sum::<u64>();
    let delivered = |d: &Device, id: &str| {
        d.node.group_history(&gid, None, 20).iter().find(|m| m.message_id == id).and_then(|m| m.receipts).map_or(0, |r| r.delivered)
    };
    // Someone who has no keys with most of the others yet, then again, then five at once.
    let sender = &room[7];
    let mut cost = Vec::new();
    for n in [1, 1, 5] {
        let before = packets();
        let sent: Vec<String> = (0..n).map(|i| sender.node.send_group_message(&gid, &format!("Message {i}")).unwrap()).collect();
        wait_until("every member confirms", Duration::from_secs(20), || {
            sent.iter().all(|id| delivered(sender, id) == N as u32 - 1)
        });
        thread::sleep(Duration::from_millis(500));
        cost.push(packets() - before);
    }
    println!("group of {N}: {} packets for the first message's receipts, {} for the next, {} for five at once", cost[0], cost[1], cost[2]);
    // One packet per member, and three more for new keys (a handshake), however many messages.
    let members = N as u64 - 1;
    assert!(cost[0] <= members * 4 + 4, "{cost:?}");
    assert!(cost[1] <= members + 2 && cost[2] <= members * 2, "{cost:?}");
}
