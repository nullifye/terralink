//! Three in-process nodes on loopback with discovery disabled and an explicit
//! A — B — C chain (A and C cannot reach each other directly).

use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use terralink_core::{
    meshtastic::{encode_from_radio as fake_radio, BROADCAST},
    ActiveSos, AlertKind, AlertState, CallMode, CallOutcome, CallState, ChatMessage, DeliveryStatus, GroupInfo, GroupReceipts, LinkDelegate, LinkKind, LoudAlert, Node,
    NodeConfig, NodeEventHandler, PeerInfo, RadioDelegate, SharedLocation, SoundMode, TerraLinkError, FRAME_SAMPLES,
};

#[derive(Default)]
struct Recorder {
    peers: Mutex<Vec<PeerInfo>>,
    messages: Mutex<Vec<ChatMessage>>,
    statuses: Mutex<Vec<(String, DeliveryStatus)>>,
    receipts: Mutex<Vec<(String, GroupReceipts)>>,
    calls: Mutex<Vec<(String, CallState)>>,
    /// The group of each call state change, in step with `calls`.
    call_groups: Mutex<Vec<Option<String>>>,
    ptt: Mutex<Vec<bool>>,
    /// Who talks or stops, on the walkie-talkie.
    ptt_from: Mutex<Vec<(String, bool)>>,
    participants: Mutex<Vec<Vec<String>>>,
    groups: Mutex<Vec<GroupInfo>>,
    groups_removed: Mutex<Vec<String>>,
    alerts: Mutex<Vec<LoudAlert>>,
    rings: Mutex<Vec<(String, AlertState)>>,
}

impl Recorder {
    /// The latest state of group `id` this device was told about.
    fn group(&self, id: &str) -> Option<GroupInfo> {
        self.groups.lock().unwrap().iter().rev().find(|g| g.group_id == id).cloned()
    }
    fn got(&self, id: &str) -> bool {
        self.messages.lock().unwrap().iter().any(|m| m.message_id == id)
    }
    fn saw(&self, state: CallState) -> bool {
        self.calls.lock().unwrap().iter().any(|(_, s)| *s == state)
    }
}

impl NodeEventHandler for Recorder {
    fn on_peer_upserted(&self, peer: PeerInfo) {
        self.peers.lock().unwrap().push(peer);
    }
    fn on_peer_lost(&self, _peer_id: String) {}
    fn on_message_received(&self, message: ChatMessage) {
        self.messages.lock().unwrap().push(message);
    }
    fn on_message_status(&self, id: String, status: DeliveryStatus) {
        self.statuses.lock().unwrap().push((id, status));
    }
    fn on_group_receipts(&self, id: String, receipts: GroupReceipts) {
        self.receipts.lock().unwrap().push((id, receipts));
    }
    fn on_call_state_changed(&self, peer: String, state: CallState, _mode: CallMode, group_id: Option<String>) {
        self.calls.lock().unwrap().push((peer, state));
        self.call_groups.lock().unwrap().push(group_id);
    }
    fn on_remote_ptt(&self, peer: String, talking: bool) {
        self.ptt.lock().unwrap().push(talking);
        self.ptt_from.lock().unwrap().push((peer, talking));
    }
    fn on_call_participants(&self, participants: Vec<String>) {
        self.participants.lock().unwrap().push(participants);
    }
    fn on_group_updated(&self, group: GroupInfo) {
        self.groups.lock().unwrap().push(group);
    }
    fn on_group_removed(&self, group_id: String) {
        self.groups_removed.lock().unwrap().push(group_id);
    }
    fn on_alert(&self, alert: LoudAlert) {
        self.alerts.lock().unwrap().push(alert);
    }
    fn on_ring_state(&self, peer_id: String, state: AlertState) {
        self.rings.lock().unwrap().push((peer_id, state));
    }
    fn on_sos_changed(&self) {}
}

fn start(name: &str) -> (Node, Arc<Recorder>) {
    let dir = std::env::temp_dir().join(format!("tl-test-{}-{}", name, uuid_like()));
    start_in(name, &dir.to_string_lossy(), 0, "0.0.1")
}

/// A node on the current app version (LoRa-aware).
fn start_new(name: &str) -> (Node, Arc<Recorder>) {
    let dir = std::env::temp_dir().join(format!("tl-test-{}-{}", name, uuid_like()));
    start_in(name, &dir.to_string_lossy(), 0, "0.5.0")
}

/// A node with groups, group calls and calls through relays (0.7.0+).
fn start_v7(name: &str) -> (Node, Arc<Recorder>) {
    let dir = std::env::temp_dir().join(format!("tl-test-{}-{}", name, uuid_like()));
    start_in(name, &dir.to_string_lossy(), 0, "0.7.0")
}

/// A node that calls over Bluetooth links (0.6.0+).
fn start_bt(name: &str) -> (Node, Arc<Recorder>) {
    let dir = std::env::temp_dir().join(format!("tl-test-{}-{}", name, uuid_like()));
    start_in(name, &dir.to_string_lossy(), 0, "0.6.0")
}

fn start_in(name: &str, dir: &str, port: u16, app: &str) -> (Node, Arc<Recorder>) {
    let rec = Arc::new(Recorder::default());
    let node = Node::start(
        NodeConfig {
            display_name: name.into(),
            storage_dir: dir.into(),
            listen_port: port,
            beacon_interval_secs: 2,
            enable_discovery: false,
            device_brand: format!("Brand-{name}"),
            device_model: "M1".into(),
            os_version: "TestOS 1".into(),
            app_version: app.into(),
        },
        rec.clone(),
    )
    .expect("node start");
    (node, rec)
}

/// Unique per node, also across tests running in parallel threads.
fn uuid_like() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{}-{:x}-{}", std::process::id(), nanos, NEXT.fetch_add(1, Ordering::Relaxed))
}

fn wait_until(what: &str, timeout: Duration, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while t.elapsed() < timeout {
        if f() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for: {what}");
}

#[test]
fn multi_hop_mesh_chat_broadcast_and_voice() {
    let (a, ra) = start("Alpha");
    let (b, rb) = start("Bravo");
    let (c, rc) = start("Charlie");
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    c.register_external_peer("127.0.0.1", b.port()).unwrap();

    // A learns about C through B's distance-vector announcements.
    wait_until("A sees C at 2 hops", Duration::from_secs(10), || {
        a.list_peers().iter().any(|p| p.peer_id == c.peer_id() && p.hop_count == 2)
    });
    assert!(a.list_peers().iter().any(|p| p.peer_id == b.peer_id() && p.hop_count == 1));

    // Routed E2EE DM (handshake also routed through B) with delivery receipt.
    let id = a.send_direct_message(c.peer_id(), "hello over two hops").unwrap();
    wait_until("C receives DM", Duration::from_secs(10), || {
        rc.messages.lock().unwrap().iter().any(|m| m.message_id == id && m.hops == 2 && !m.is_outgoing)
    });
    wait_until("A gets Delivered", Duration::from_secs(10), || {
        ra.statuses.lock().unwrap().iter().any(|(m, s)| m == &id && *s == DeliveryStatus::Delivered)
    });
    // B relayed it but cannot read it.
    assert!(rb.messages.lock().unwrap().iter().all(|m| m.message_id != id));
    assert_eq!(
        a.history(Some(c.peer_id()), 10).last().unwrap().status,
        DeliveryStatus::Delivered
    );

    // Emergency broadcast floods to everyone exactly once.
    let bid = a.send_broadcast_message("EMERGENCY: water at the school").unwrap();
    wait_until("C receives broadcast", Duration::from_secs(10), || {
        rc.messages.lock().unwrap().iter().any(|m| m.message_id == bid)
    });
    thread::sleep(Duration::from_millis(500));
    assert_eq!(rc.messages.lock().unwrap().iter().filter(|m| m.message_id == bid).count(), 1);
    assert_eq!(rb.messages.lock().unwrap().iter().filter(|m| m.message_id == bid).count(), 1);
    assert_eq!(c.history(None, 10).len(), 1);

    // A shared location rides in the signed text and parses on arrival.
    let text = terralink_core::with_location("Two injured".into(), 3.0738123, 101.5183349, Some(12.0)).unwrap();
    let lid = a.send_broadcast_message(&text).unwrap();
    wait_until("C receives the location", Duration::from_secs(10), || {
        rc.messages.lock().unwrap().iter().any(|m| m.message_id == lid)
    });
    let got = rc.messages.lock().unwrap().iter().find(|m| m.message_id == lid).unwrap().text.clone();
    assert_eq!(got, text);
    let split = terralink_core::split_location(got);
    assert_eq!(split.body, "Two injured");
    let at = split.location.unwrap();
    assert_eq!((at.latitude, at.longitude, at.accuracy_m), (3.07381, 101.51833, Some(12)));

    // Voice needs a direct link.
    assert!(a.start_call(c.peer_id(), CallMode::FullDuplex).is_err());

    // Full-duplex call A ↔ B.
    a.start_call(b.peer_id(), CallMode::FullDuplex).unwrap();
    wait_until("B rings", Duration::from_secs(10), || {
        rb.calls.lock().unwrap().iter().any(|(_, s)| *s == CallState::RingingIncoming)
    });
    b.accept_call().unwrap();
    wait_until("A connected", Duration::from_secs(10), || {
        ra.calls.lock().unwrap().iter().any(|(_, s)| *s == CallState::Connected)
    });

    let (aa, ba) = (a.audio(), b.audio());
    let mut tone = [0i16; FRAME_SAMPLES];
    for (i, s) in tone.iter_mut().enumerate() {
        *s = ((i as f32 * 0.17).sin() * 9000.0) as i16;
    }
    let (mut ea, mut eb) = (0f64, 0f64);
    let mut out = [0i16; FRAME_SAMPLES];
    for _ in 0..100 {
        aa.write_capture(&tone);
        ba.write_capture(&tone);
        thread::sleep(Duration::from_millis(20));
        aa.read_playback(&mut out);
        ea += out.iter().map(|s| (*s as f64).powi(2)).sum::<f64>();
        ba.read_playback(&mut out);
        eb += out.iter().map(|s| (*s as f64).powi(2)).sum::<f64>();
    }
    assert!(ea > 0.0 && eb > 0.0, "audio must flow both ways (A {ea}, B {eb})");
    let sa = a.call_stats().unwrap();
    let sb = b.call_stats().unwrap();
    println!("A stats {sa:?}\nB stats {sb:?}");
    assert!(sa.packets_received > 50 && sb.packets_received > 50);
    assert!(sa.packet_loss_pct < 1.0 && sb.packet_loss_pct < 1.0);
    assert!(sa.bitrate_kbps > 5.0 && sa.bitrate_kbps < 40.0);

    a.end_call();
    wait_until("B sees Ended", Duration::from_secs(10), || {
        rb.calls.lock().unwrap().iter().any(|(_, s)| *s == CallState::Ended)
    });
    assert!(b.call_stats().is_none());

    // Both sides keep a "completed call" entry in the conversation.
    let rec = a.history(Some(b.peer_id()), 10).into_iter().rev().find_map(|m| m.call.map(|c| (m.is_outgoing, c)));
    let (out, call) = rec.expect("A has a call record");
    assert!(out && call.outcome == CallOutcome::Completed && call.mode == CallMode::FullDuplex);
    let rec = b.history(Some(a.peer_id()), 10).into_iter().rev().find_map(|m| m.call.map(|c| (m.is_outgoing, c)));
    let (out, call) = rec.expect("B has a call record");
    assert!(!out && call.outcome == CallOutcome::Completed);

    // A walkie-talkie call that B declines.
    rb.calls.lock().unwrap().clear();
    ra.calls.lock().unwrap().clear();
    a.start_call(b.peer_id(), CallMode::PushToTalk).unwrap();
    wait_until("B rings again", Duration::from_secs(10), || {
        rb.calls.lock().unwrap().iter().any(|(_, s)| *s == CallState::RingingIncoming)
    });
    b.reject_call();
    wait_until("A sees Rejected", Duration::from_secs(10), || {
        ra.calls.lock().unwrap().iter().any(|(_, s)| *s == CallState::Rejected)
    });
    let last = |n: &Node, peer: &str| n.history(Some(peer), 1).pop().and_then(|m| m.call).unwrap();
    assert_eq!(last(&a, b.peer_id()).outcome, CallOutcome::Declined);
    assert_eq!(last(&b, a.peer_id()).outcome, CallOutcome::Declined);
    assert_eq!(last(&b, a.peer_id()).mode, CallMode::PushToTalk);

    // Redialling within 15 s of a declined call is refused automatically (anti-spam) ...
    rb.calls.lock().unwrap().clear();
    ra.calls.lock().unwrap().clear();
    a.start_call(b.peer_id(), CallMode::FullDuplex).unwrap();
    wait_until("A's quick redial is declined", Duration::from_secs(10), || {
        ra.calls.lock().unwrap().iter().any(|(_, s)| *s == CallState::Rejected)
    });
    assert!(rb.calls.lock().unwrap().is_empty(), "B rang during the invite cooldown");
    // ... unless the caller is trusted.
    b.set_peer_trusted(a.peer_id(), true).unwrap();

    // Hanging up an unanswered incoming call counts as declining it, on both sides.
    rb.calls.lock().unwrap().clear();
    ra.calls.lock().unwrap().clear();
    a.start_call(b.peer_id(), CallMode::FullDuplex).unwrap();
    wait_until("B rings a third time", Duration::from_secs(10), || {
        rb.calls.lock().unwrap().iter().any(|(_, s)| *s == CallState::RingingIncoming)
    });
    b.end_call();
    wait_until("A sees Rejected again", Duration::from_secs(10), || {
        ra.calls.lock().unwrap().iter().any(|(_, s)| *s == CallState::Rejected)
    });
    assert_eq!(last(&a, b.peer_id()).outcome, CallOutcome::Declined);
    assert_eq!(last(&b, a.peer_id()).outcome, CallOutcome::Declined);

    a.stop();
    b.stop();
    c.stop();
}

#[test]
fn store_and_forward_when_peer_appears_later() {
    let (a, ra) = start("Delta");
    let (b, rb) = start("Echo");
    // Queue a message to B before any route exists.
    let id = a.send_direct_message(b.peer_id(), "queued while offline").unwrap();
    thread::sleep(Duration::from_millis(500));
    assert!(ra.statuses.lock().unwrap().is_empty());
    assert_eq!(a.history(Some(b.peer_id()), 1)[0].status, DeliveryStatus::Pending);

    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_until("B receives queued DM", Duration::from_secs(10), || {
        rb.messages.lock().unwrap().iter().any(|m| m.message_id == id)
    });
    wait_until("A gets Delivered", Duration::from_secs(10), || {
        ra.statuses.lock().unwrap().iter().any(|(m, s)| m == &id && *s == DeliveryStatus::Delivered)
    });
    a.stop();
    b.stop();
}

#[test]
fn rename_reaches_connected_peer() {
    let (a, _ra) = start("Foxtrot");
    let (b, rb) = start("Golf");
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_until("B knows A", Duration::from_secs(10), || {
        rb.peers.lock().unwrap().iter().any(|p| p.peer_id == a.peer_id())
    });

    assert!(a.set_display_name("   ").is_err());
    a.set_display_name("  Foxtrot Renamed ").unwrap();
    assert_eq!(a.identity().display_name, "Foxtrot Renamed");
    wait_until("B sees the new name", Duration::from_secs(10), || {
        rb.peers.lock().unwrap().iter().any(|p| p.peer_id == a.peer_id() && p.display_name == "Foxtrot Renamed")
    });

    // Outgoing broadcasts carry the new name.
    let id = a.send_broadcast_message("hello again").unwrap();
    wait_until("B gets the broadcast", Duration::from_secs(10), || {
        rb.messages.lock().unwrap().iter().any(|m| m.message_id == id && m.sender_name == "Foxtrot Renamed")
    });
    a.stop();
    b.stop();
}

#[test]
fn telemetry_meta_battery_safety_rtt_and_stats() {
    let (a, ra) = start("Alpha");
    let (b, _rb) = start("Bravo");
    let (c, rc) = start("Charlie");
    a.set_battery_status(42, true);
    a.set_sound_status(SoundMode::Vibrate, 0);
    a.set_network_mode("Local LAN");
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    c.register_external_peer("127.0.0.1", b.port()).unwrap();

    // B sees A's device meta and status directly (hello / announce).
    wait_until("B sees A's meta and battery", Duration::from_secs(10), || {
        b.list_peers().iter().any(|p| {
            p.peer_id == a.peer_id()
                && p.device_brand == "Brand-Alpha"
                && p.os_version == "TestOS 1"
                && p.app_version == "0.0.1"
                && p.battery_percent == 42
                && p.battery_charging
                && p.network_mode == "Local LAN"
                && p.beacon_interval_secs == 2
                && p.sound_mode == SoundMode::Vibrate
                && p.volume_percent == 0
        })
    });
    // C sees the same at 2 hops (relayed in B's announce list), without a distance.
    wait_until("C sees A's meta at 2 hops", Duration::from_secs(10), || {
        rc.peers.lock().unwrap().iter().any(|p| {
            p.peer_id == a.peer_id() && p.hop_count == 2 && p.device_brand == "Brand-Alpha" && p.battery_percent == 42
        })
    });
    let ca = c.list_peers().into_iter().find(|p| p.peer_id == a.peer_id()).unwrap();
    assert!(ca.estimated_meters < 0.0);
    // Unplugging is pushed immediately and travels both hops.
    a.set_battery_status(41, false);
    wait_until("C sees A unplugged", Duration::from_secs(10), || {
        c.list_peers().iter().any(|p| p.peer_id == a.peer_id() && p.battery_percent == 41 && !p.battery_charging)
    });
    // Switching to silent is pushed immediately and reaches the 2-hop peer too.
    a.set_sound_status(SoundMode::Silent, 0);
    wait_until("C sees A silent", Duration::from_secs(10), || {
        c.list_peers().iter().any(|p| p.peer_id == a.peer_id() && p.sound_mode == SoundMode::Silent)
    });
    // Relay reach is self-reported: B has 2 direct neighbours.
    wait_until("A sees B's reach", Duration::from_secs(10), || {
        a.list_peers().iter().any(|p| p.peer_id == b.peer_id() && p.direct_neighbors == 2 && p.reachable_peers == 2)
    });

    // BLE RSSI: a sighting by id prefix sets a distance on the direct neighbour only.
    a.update_peer_rssi(&b.peer_id()[..8], -59);
    let ab = a.list_peers().into_iter().find(|p| p.peer_id == b.peer_id()).unwrap();
    assert_eq!(ab.rssi_dbm, -59);
    assert!((ab.estimated_meters - 1.0).abs() < 0.2, "{}", ab.estimated_meters);
    assert!(ra.peers.lock().unwrap().iter().any(|p| p.peer_id == b.peer_id() && p.rssi_dbm == -59));

    // Before any secure contact there is no key.
    let d = a.peer_details(c.peer_id()).unwrap();
    assert!(d.safety_number.is_none());
    assert!(a.set_peer_verified(c.peer_id(), true).is_err());

    // A DM (routed through B) establishes a Noise session and a delivery receipt → RTT.
    let id = a.send_direct_message(c.peer_id(), "ping").unwrap();
    wait_until("A gets Delivered", Duration::from_secs(10), || {
        ra.statuses.lock().unwrap().iter().any(|(m, s)| m == &id && *s == DeliveryStatus::Delivered)
    });
    let da = a.peer_details(c.peer_id()).unwrap();
    let dc = c.peer_details(a.peer_id()).unwrap();
    let sn = da.safety_number.clone().expect("A knows C's key");
    assert_eq!(Some(sn.clone()), dc.safety_number, "safety numbers match on both ends");
    assert_eq!(sn.len(), 35);
    assert!(da.rtt_ms.is_some_and(|r| r > 0.0 && r < 5000.0), "{:?}", da.rtt_ms);
    assert_eq!((da.messages_sent, da.messages_received, da.calls), (1, 0, 0));
    assert_eq!((dc.messages_sent, dc.messages_received), (0, 1));
    assert!(da.first_contact_epoch.is_some());
    assert!(!da.verified);
    a.set_peer_verified(c.peer_id(), true).unwrap();
    assert!(a.peer_details(c.peer_id()).unwrap().verified);
    assert!(a.peer_details(a.peer_id()).is_none());
}

#[test]
fn block_is_personal_and_relayed_for_others() {
    let (a, _ra) = start("Alpha");
    let (b, rb) = start("Bravo");
    let (c, rc) = start("Charlie");
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    c.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_until("A sees C", Duration::from_secs(10), || {
        a.list_peers().iter().any(|p| p.peer_id == c.peer_id())
    });
    // B blocks A: A disappears from B's list, but B still relays A's traffic to C.
    b.set_peer_blocked(a.peer_id(), true).unwrap();
    assert!(b.list_peers().iter().all(|p| p.peer_id != a.peer_id()));
    assert!(b.known_peers().iter().any(|k| k.peer_id == a.peer_id() && k.is_blocked));
    let id = a.send_direct_message(c.peer_id(), "through the blocker").unwrap();
    wait_until("C receives A's DM via B", Duration::from_secs(10), || {
        rc.messages.lock().unwrap().iter().any(|m| m.message_id == id)
    });
    let bid = a.send_broadcast_message("broadcast from A").unwrap();
    wait_until("C receives A's broadcast via B", Duration::from_secs(10), || {
        rc.messages.lock().unwrap().iter().any(|m| m.message_id == bid)
    });
    let dm = a.send_direct_message(b.peer_id(), "let me in").unwrap();
    thread::sleep(Duration::from_millis(1500));
    let got = rb.messages.lock().unwrap();
    assert!(got.iter().all(|m| m.message_id != bid && m.message_id != dm), "B received from blocked A");
    drop(got);
    assert!(b.start_call(a.peer_id(), CallMode::FullDuplex).is_err());
    // Unblocking shows A again and lets queued traffic through (A's outbox retries).
    b.set_peer_blocked(a.peer_id(), false).unwrap();
    assert!(b.list_peers().iter().any(|p| p.peer_id == a.peer_id()));
    wait_until("B gets A's DM after unblock", Duration::from_secs(30), || {
        rb.messages.lock().unwrap().iter().any(|m| m.message_id == dm)
    });
}

#[test]
fn trusted_only_requests_calls_and_rate_limit() {
    let (a, _ra) = start("Alpha");
    let (b, rb) = start("Bravo");
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_until("A and B see each other", Duration::from_secs(10), || {
        a.list_peers().iter().any(|p| p.peer_id == b.peer_id()) && b.list_peers().iter().any(|p| p.peer_id == a.peer_id())
    });
    assert!(b.known_peers().iter().any(|k| k.peer_id == a.peer_id() && k.connection_count == 1));

    // Flood: 15 DMs at once from an untrusted peer → a burst of 10 gets in, then a 60 s mute.
    for i in 0..15 {
        a.send_direct_message(b.peer_id(), &format!("spam {i}")).unwrap();
    }
    wait_until("B gets the burst", Duration::from_secs(10), || {
        rb.messages.lock().unwrap().iter().filter(|m| m.text.starts_with("spam")).count() >= 10
    });
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(rb.messages.lock().unwrap().iter().filter(|m| m.text.starts_with("spam")).count(), 10);

    // Trusted-only mode: calls from strangers are declined, DMs become silent requests.
    let (d, _rd) = start("Delta");
    d.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_until("B sees D", Duration::from_secs(10), || {
        b.list_peers().iter().any(|p| p.peer_id == d.peer_id())
    });
    b.set_trusted_only_mode(true);
    assert!(b.trusted_only_mode());
    let rid = d.send_direct_message(b.peer_id(), "hello stranger").unwrap();
    wait_until("B stores a message request", Duration::from_secs(10), || {
        rb.messages.lock().unwrap().iter().any(|m| m.message_id == rid && m.is_request)
    });
    assert!(b.known_peers().iter().any(|k| k.peer_id == d.peer_id() && k.has_request));
    d.start_call(b.peer_id(), CallMode::FullDuplex).unwrap();
    thread::sleep(Duration::from_millis(1500));
    assert!(rb.calls.lock().unwrap().is_empty(), "B rang for a stranger");
    // Trusting accepts the request; the trusted peer can now call.
    b.set_peer_trusted(d.peer_id(), true).unwrap();
    let k = b.known_peers().into_iter().find(|k| k.peer_id == d.peer_id()).unwrap();
    assert!(k.is_trusted && !k.has_request);
    let det = b.peer_details(d.peer_id()).unwrap();
    assert!(det.trusted && !det.blocked);
    d.end_call();
    thread::sleep(Duration::from_millis(300));
    d.start_call(b.peer_id(), CallMode::FullDuplex).unwrap();
    wait_until("B rings for trusted D", Duration::from_secs(10), || {
        rb.calls.lock().unwrap().iter().any(|(p, s)| p == d.peer_id() && *s == CallState::RingingIncoming)
    });
}

// ---------------------------------------------------------------------------
// Bluetooth links over an in-memory radio
// ---------------------------------------------------------------------------

enum RadioEvent {
    Data(usize, u32, Vec<u8>),
    Closed(usize, u32),
}

/// Pipes link bytes between nodes on a pump thread, as a platform's L2CAP driver would.
struct Radio {
    nodes: Mutex<Vec<Arc<Node>>>,
    /// (node, link) → the other end.
    ends: Mutex<std::collections::HashMap<(usize, u32), (usize, u32)>>,
    tx: Mutex<std::sync::mpsc::Sender<RadioEvent>>,
    /// Held while a link's two ends open, so no bytes arrive at an end not yet open.
    pump: Mutex<()>,
    /// Frames vanish without an error, like a path that just died.
    muted: std::sync::atomic::AtomicBool,
    /// Links that lose everything, without either end noticing.
    dead: Mutex<std::collections::HashSet<u32>>,
    /// Voice frames each node sent.
    voice_frames: Mutex<std::collections::HashMap<usize, usize>>,
    /// (node, link, realtime) as the core asked.
    realtime: Mutex<Vec<(usize, u32, bool)>>,
}

impl Radio {
    fn new() -> Arc<Self> {
        let (tx, rx) = std::sync::mpsc::channel::<RadioEvent>();
        let radio = Arc::new(Self {
            nodes: Mutex::new(Vec::new()),
            ends: Mutex::default(),
            tx: Mutex::new(tx),
            pump: Mutex::new(()),
            muted: std::sync::atomic::AtomicBool::new(false),
            dead: Mutex::default(),
            voice_frames: Mutex::default(),
            realtime: Mutex::default(),
        });
        let weak = Arc::downgrade(&radio);
        thread::spawn(move || {
            while let Ok(ev) = rx.recv() {
                let Some(radio) = weak.upgrade() else { return };
                let _pump = radio.pump.lock().unwrap();
                let nodes = radio.nodes.lock().unwrap().clone();
                match ev {
                    RadioEvent::Data(n, link, data) => nodes[n].link_data(link, data),
                    RadioEvent::Closed(n, link) => nodes[n].link_closed(link),
                }
            }
        });
        radio
    }

    fn add(self: &Arc<Self>, node: Node) -> Arc<Node> {
        let node = Arc::new(node);
        let mut nodes = self.nodes.lock().unwrap();
        node.set_link_delegate(Arc::new(FakeBle { me: nodes.len(), radio: self.clone() }));
        nodes.push(node.clone());
        node
    }

    /// Node `from` opens link `link` to node `to` (both ends use the same id).
    fn connect(&self, from: usize, to: usize, link: u32) {
        {
            let mut ends = self.ends.lock().unwrap();
            ends.insert((from, link), (to, link));
            ends.insert((to, link), (from, link));
        }
        let nodes = self.nodes.lock().unwrap().clone();
        let _pump = self.pump.lock().unwrap();
        nodes[from].link_opened(link, true);
        nodes[to].link_opened(link, false);
    }

    fn open_links(&self) -> usize {
        self.ends.lock().unwrap().len() / 2
    }
}

struct FakeBle {
    me: usize,
    radio: Arc<Radio>,
}

impl LinkDelegate for FakeBle {
    fn send_frame(&self, link_id: u32, data: Vec<u8>) -> bool {
        if self.radio.muted.load(std::sync::atomic::Ordering::Relaxed) || self.radio.dead.lock().unwrap().contains(&link_id) {
            return true;
        }
        let to = self.radio.ends.lock().unwrap().get(&(self.me, link_id)).copied();
        match to {
            Some((n, l)) => self.radio.tx.lock().unwrap().send(RadioEvent::Data(n, l, data)).is_ok(),
            None => false,
        }
    }
    fn send_voice(&self, link_id: u32, data: Vec<u8>) -> bool {
        *self.radio.voice_frames.lock().unwrap().entry(self.me).or_insert(0) += 1;
        self.send_frame(link_id, data)
    }
    fn link_realtime(&self, link_id: u32, realtime: bool) {
        self.radio.realtime.lock().unwrap().push((self.me, link_id, realtime));
    }
    fn close_link(&self, link_id: u32) {
        let mut ends = self.radio.ends.lock().unwrap();
        if let Some((n, l)) = ends.remove(&(self.me, link_id)) {
            ends.remove(&(n, l));
            let _ = self.radio.tx.lock().unwrap().send(RadioEvent::Closed(n, l));
        }
    }
}

fn peer_kind(node: &Node, id: &str) -> Option<(u8, LinkKind)> {
    node.list_peers().into_iter().find(|p| p.peer_id == id).map(|p| (p.hop_count, p.link_kind))
}

#[test]
fn bluetooth_link_carries_chat_relay_and_hands_over_to_ip() {
    let radio = Radio::new();
    let (a, ra) = start("BtAlpha");
    let (b, rb) = start("BtBravo");
    let (c, rc) = start("BtCharlie");
    let (a, b) = (radio.add(a), radio.add(b));
    // A — B over Bluetooth only; B — C over TCP.
    assert!(a.link_wanted(&b.peer_id()[..8]));
    radio.connect(0, 1, 1);
    c.register_external_peer("127.0.0.1", b.port()).unwrap();

    wait_until("A sees B over Bluetooth", Duration::from_secs(10), || {
        peer_kind(&a, b.peer_id()) == Some((1, LinkKind::Bluetooth))
    });
    let info = a.list_peers().into_iter().find(|p| p.peer_id == b.peer_id()).unwrap();
    assert_eq!((info.ip_address.as_str(), info.port), ("", 0));
    assert!(!a.link_wanted(&b.peer_id()[..8]), "already linked");
    wait_until("A sees C through B", Duration::from_secs(10), || {
        peer_kind(&a, c.peer_id()) == Some((2, LinkKind::Relayed))
    });

    // E2EE DM across the Bluetooth hop and a TCP hop, with its receipt.
    let id = a.send_direct_message(c.peer_id(), "over bluetooth then wifi").unwrap();
    wait_until("C receives DM", Duration::from_secs(10), || {
        rc.messages.lock().unwrap().iter().any(|m| m.message_id == id && m.hops == 2)
    });
    wait_until("A gets Delivered", Duration::from_secs(10), || {
        ra.statuses.lock().unwrap().iter().any(|(m, s)| m == &id && *s == DeliveryStatus::Delivered)
    });
    let bid = c.send_broadcast_message("EMERGENCY over bluetooth").unwrap();
    wait_until("A receives broadcast", Duration::from_secs(10), || {
        ra.messages.lock().unwrap().iter().any(|m| m.message_id == bid)
    });
    assert!(rb.messages.lock().unwrap().iter().any(|m| m.message_id == bid));

    // Builds before 0.6.0 can't call over Bluetooth.
    assert_eq!(a.start_call(b.peer_id(), CallMode::FullDuplex), Err(TerraLinkError::VoiceNeedsWifi));

    // IP reaches B and is used at once. The Bluetooth link stays for a while, should IP go again
    // (the routing table's tests cover when it closes).
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_until("A reaches B over IP", Duration::from_secs(10), || {
        peer_kind(&a, b.peer_id()) == Some((1, LinkKind::Ip))
    });
    assert!(!a.link_wanted(&b.peer_id()[..8]), "IP works");
    assert!(radio.open_links() > 0, "kept in reserve");
}

/// A tone frame, and the energy of what one node plays back.
fn tone() -> [i16; FRAME_SAMPLES] {
    let mut t = [0i16; FRAME_SAMPLES];
    for (i, s) in t.iter_mut().enumerate() {
        *s = ((i as f32 * 0.17).sin() * 9000.0) as i16;
    }
    t
}

/// Feeds `frames` of tone into the nodes that talk (and silence into the others, as a real
/// microphone would), 20 ms apart, and returns the playback energy each node heard.
fn talk(nodes: &[(&Arc<Node>, bool)], frames: usize) -> Vec<f64> {
    let t = tone();
    let quiet = [0i16; FRAME_SAMPLES];
    let mut out = [0i16; FRAME_SAMPLES];
    let mut energy = vec![0f64; nodes.len()];
    for _ in 0..frames {
        for (n, speaks) in nodes {
            n.audio().write_capture(if *speaks { &t } else { &quiet });
        }
        thread::sleep(Duration::from_millis(20));
        for (i, (n, _)) in nodes.iter().enumerate() {
            n.audio().read_playback(&mut out);
            energy[i] += out.iter().map(|s| (*s as f64).powi(2)).sum::<f64>();
        }
    }
    energy
}

/// Two 0.6.0 nodes over one Bluetooth link, called and connected.
/// The link's radio, then each side's node and recorder.
type BtCall = (Arc<Radio>, Arc<Node>, Arc<Recorder>, Arc<Node>, Arc<Recorder>);

fn bt_call(mode: CallMode) -> BtCall {
    let radio = Radio::new();
    let (a, ra) = start_bt("CallAlpha");
    let (b, rb) = start_bt("CallBravo");
    let (a, b) = (radio.add(a), radio.add(b));
    radio.connect(0, 1, 1);
    wait_until("A sees B over Bluetooth", Duration::from_secs(10), || {
        peer_kind(&a, b.peer_id()) == Some((1, LinkKind::Bluetooth))
    });
    let info = a.list_peers().into_iter().find(|p| p.peer_id == b.peer_id()).unwrap();
    assert!(info.status.can_call, "a 0.6.0 peer over Bluetooth can be called");
    assert_eq!(info.status.route_label, "Bluetooth link");
    a.start_call(b.peer_id(), mode).unwrap();
    wait_until("B rings", Duration::from_secs(10), || {
        rb.calls.lock().unwrap().iter().any(|(_, s)| *s == CallState::RingingIncoming)
    });
    b.accept_call().unwrap();
    wait_until("A connected", Duration::from_secs(10), || {
        ra.calls.lock().unwrap().iter().any(|(_, s)| *s == CallState::Connected)
    });
    (radio, a, ra, b, rb)
}

#[test]
fn bluetooth_link_carries_a_call() {
    let (radio, a, _ra, b, rb) = bt_call(CallMode::FullDuplex);
    let heard = talk(&[(&a, true), (&b, true)], 100);
    assert!(heard[0] > 0.0 && heard[1] > 0.0, "audio both ways over Bluetooth ({heard:?})");
    let (sa, sb) = (a.call_stats().unwrap(), b.call_stats().unwrap());
    println!("A {sa:?}\nB {sb:?}");
    assert_eq!((sa.transport.as_str(), sb.transport.as_str()), ("Bluetooth", "Bluetooth"));
    assert!(sa.packets_received > 50 && sb.packets_received > 50);
    assert!(sa.packet_loss_pct < 1.0 && sb.packet_loss_pct < 1.0);
    assert!(sa.bitrate_kbps > 4.0 && sa.bitrate_kbps < 30.0, "lower bitrate on Bluetooth");
    let voice = radio.voice_frames.lock().unwrap().clone();
    assert!(voice.get(&0).copied().unwrap_or(0) > 50 && voice.get(&1).copied().unwrap_or(0) > 50);
    let rt = radio.realtime.lock().unwrap().clone();
    assert!(rt.contains(&(0, 1, true)) && rt.contains(&(1, 1, true)), "asked for low latency: {rt:?}");

    // Wi-Fi arrives mid-call: voice carries on over UDP.
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_until("both on Wi-Fi", Duration::from_secs(10), || {
        a.call_stats().is_some_and(|s| s.transport == "Wi-Fi") && b.call_stats().is_some_and(|s| s.transport == "Wi-Fi")
    });
    let before = (a.call_stats().unwrap().packets_received, b.call_stats().unwrap().packets_received);
    let heard = talk(&[(&a, true), (&b, true)], 50);
    assert!(heard[0] > 0.0 && heard[1] > 0.0, "audio both ways after the handover ({heard:?})");
    let after = (a.call_stats().unwrap().packets_received, b.call_stats().unwrap().packets_received);
    assert!(after.0 > before.0 + 20 && after.1 > before.1 + 20, "{before:?} -> {after:?}");

    a.end_call();
    wait_until("B sees Ended", Duration::from_secs(10), || {
        rb.calls.lock().unwrap().iter().any(|(_, s)| *s == CallState::Ended)
    });
    let call = b.history(Some(a.peer_id()), 10).into_iter().rev().find_map(|m| m.call).expect("call record");
    assert_eq!(call.outcome, CallOutcome::Completed);
}

#[test]
fn bluetooth_link_carries_push_to_talk() {
    let (radio, a, _ra, b, rb) = bt_call(CallMode::PushToTalk);
    // Nothing goes out until the talk button is held.
    talk(&[(&a, true), (&b, false)], 25);
    assert_eq!(b.call_stats().unwrap().packets_received, 0);

    a.set_ptt_transmitting(true);
    wait_until("B sees A talking", Duration::from_secs(5), || rb.ptt.lock().unwrap().last() == Some(&true));
    let heard = talk(&[(&a, true), (&b, false)], 50);
    assert!(heard[1] > 0.0, "B hears A while the button is held");
    let got = b.call_stats().unwrap().packets_received;
    assert!(got > 30, "{got} packets");
    a.set_ptt_transmitting(false);
    wait_until("B sees A stop", Duration::from_secs(5), || rb.ptt.lock().unwrap().last() == Some(&false));
    talk(&[(&a, true), (&b, false)], 15);
    let quiet = b.call_stats().unwrap().packets_received;
    talk(&[(&a, true), (&b, false)], 25);
    assert_eq!(b.call_stats().unwrap().packets_received, quiet, "released: nothing more is sent");

    // Long Range: a lower bitrate and two packets per frame; pressing again resyncs playback.
    a.set_link_slow(1, true);
    wait_until("A on Long Range", Duration::from_secs(5), || {
        a.call_stats().is_some_and(|s| s.transport == "Bluetooth Long Range")
    });
    let frames_before = radio.voice_frames.lock().unwrap().get(&0).copied().unwrap_or(0);
    let sent_before = a.call_stats().unwrap().packets_sent;
    a.set_ptt_transmitting(true);
    let heard = talk(&[(&a, true), (&b, false)], 60);
    a.set_ptt_transmitting(false);
    assert!(heard[1] > 0.0, "B hears A over Long Range");
    let frames = radio.voice_frames.lock().unwrap().get(&0).copied().unwrap_or(0) - frames_before;
    let sent = (a.call_stats().unwrap().packets_sent - sent_before) as usize;
    assert!(sent > 30, "{sent} packets");
    assert!(frames * 2 <= sent + 2, "two packets per frame on Long Range ({frames} frames, {sent} packets)");
    assert!(b.call_stats().unwrap().packets_received > quiet + 30);
}

#[test]
fn a_bluetooth_call_ends_when_the_link_is_lost() {
    let (radio, a, ra, b, rb) = bt_call(CallMode::FullDuplex);
    talk(&[(&a, true), (&b, true)], 20);
    // Out of range: the radio drops the link on both ends.
    let ends: Vec<(usize, u32)> = radio.ends.lock().unwrap().drain().map(|(k, _)| k).collect();
    let nodes = radio.nodes.lock().unwrap().clone();
    for (n, link) in ends {
        nodes[n].link_closed(link);
    }
    wait_until("both calls end", Duration::from_secs(15), || {
        ra.calls.lock().unwrap().iter().any(|(_, s)| *s == CallState::Ended)
            && rb.calls.lock().unwrap().iter().any(|(_, s)| *s == CallState::Ended)
    });
    assert!(a.call_stats().is_none() && b.call_stats().is_none());
}

#[test]
fn bluetooth_calls_need_both_sides_on_0_6_0() {
    let radio = Radio::new();
    let (a, _) = start_bt("NewAlpha");
    let (b, rb) = start("OldBravo");
    let (a, b) = (radio.add(a), radio.add(b));
    radio.connect(0, 1, 1);
    wait_until("A sees B over Bluetooth", Duration::from_secs(10), || {
        peer_kind(&a, b.peer_id()) == Some((1, LinkKind::Bluetooth))
    });
    let info = a.list_peers().into_iter().find(|p| p.peer_id == b.peer_id()).unwrap();
    assert!(!info.status.can_call);
    assert_eq!(info.status.call_hint, "Bluetooth calls need TerraLink 0.6.0 or later on both devices");
    assert_eq!(a.start_call(b.peer_id(), CallMode::FullDuplex), Err(TerraLinkError::VoiceNeedsWifi));
    assert_eq!(a.start_call(b.peer_id(), CallMode::PushToTalk), Err(TerraLinkError::VoiceNeedsWifi));
    thread::sleep(Duration::from_millis(300));
    assert!(rb.calls.lock().unwrap().is_empty(), "the old peer never rings");
    assert_eq!(radio.voice_frames.lock().unwrap().len(), 0, "no voice frames to an old peer");
    // The old peer's link still carries messages.
    assert!(a.send_direct_message(b.peer_id(), "still texting").is_ok());
}

#[test]
fn bluetooth_duplicate_links_settle_on_one_and_drops_lose_the_peer() {
    let radio = Radio::new();
    let (a, _) = start("DupAlpha");
    let (b, _) = start("DupBravo");
    let (a, b) = (radio.add(a), radio.add(b));
    // Both sides connect at once.
    radio.connect(0, 1, 10);
    radio.connect(1, 0, 20);
    wait_until("both see each other", Duration::from_secs(10), || {
        peer_kind(&a, b.peer_id()) == Some((1, LinkKind::Bluetooth))
            && peer_kind(&b, a.peer_id()) == Some((1, LinkKind::Bluetooth))
    });
    wait_until("one link left", Duration::from_secs(10), || radio.open_links() == 1);
    // The one opened by the lower PeerID survives.
    let kept = if a.peer_id() < b.peer_id() { 10 } else { 20 };
    assert!(radio.ends.lock().unwrap().contains_key(&(0, kept)));
    thread::sleep(Duration::from_millis(300));
    assert_eq!(peer_kind(&a, b.peer_id()), Some((1, LinkKind::Bluetooth)));

    // Out of range: the radio drops the link on both ends.
    let ends: Vec<(usize, u32)> = radio.ends.lock().unwrap().drain().map(|(k, _)| k).collect();
    let nodes = radio.nodes.lock().unwrap().clone();
    for (n, link) in ends {
        nodes[n].link_closed(link);
    }
    wait_until("peers lost", Duration::from_secs(10), || {
        peer_kind(&a, b.peer_id()).is_none() && peer_kind(&b, a.peer_id()).is_none()
    });
    assert!(a.link_wanted(&b.peer_id()[..8]));
}

#[test]
fn messages_hop_across_a_bluetooth_only_chain() {
    let radio = Radio::new();
    let (a, ra) = start("ChainAlpha");
    let (b, rb) = start("ChainBravo");
    let (c, rc) = start("ChainCharlie");
    let (a, b, c) = (radio.add(a), radio.add(b), radio.add(c));
    // A — B — C, every hop over Bluetooth; A and C are out of each other's range.
    radio.connect(0, 1, 1);
    radio.connect(1, 2, 2);

    wait_until("A sees C two Bluetooth hops away", Duration::from_secs(15), || {
        peer_kind(&a, c.peer_id()) == Some((2, LinkKind::Relayed))
    });
    assert_eq!(peer_kind(&a, b.peer_id()), Some((1, LinkKind::Bluetooth)));
    assert_eq!(peer_kind(&c, b.peer_id()), Some((1, LinkKind::Bluetooth)));
    let route = a.list_peers().into_iter().find(|p| p.peer_id == c.peer_id()).unwrap();
    assert_eq!(route.route_parent, b.peer_id());

    // E2EE DM across both hops, with its delivery receipt coming back the same way.
    let id = a.send_direct_message(c.peer_id(), "two hops, no wifi").unwrap();
    wait_until("C receives DM", Duration::from_secs(15), || {
        rc.messages.lock().unwrap().iter().any(|m| m.message_id == id && m.hops == 2 && !m.is_outgoing)
    });
    wait_until("A gets Delivered", Duration::from_secs(15), || {
        ra.statuses.lock().unwrap().iter().any(|(m, s)| m == &id && *s == DeliveryStatus::Delivered)
    });
    // B relayed it but cannot read it.
    assert!(rb.messages.lock().unwrap().iter().all(|m| m.message_id != id));

    // A broadcast from the far end reaches everyone once.
    let bid = c.send_broadcast_message("EMERGENCY down the chain").unwrap();
    wait_until("A receives broadcast", Duration::from_secs(15), || {
        ra.messages.lock().unwrap().iter().any(|m| m.message_id == bid)
    });
    thread::sleep(Duration::from_millis(300));
    assert_eq!(ra.messages.lock().unwrap().iter().filter(|m| m.message_id == bid).count(), 1);
    assert_eq!(rb.messages.lock().unwrap().iter().filter(|m| m.message_id == bid).count(), 1);

    // Voice can't use a relayed route, nor a Bluetooth hop.
    assert!(a.start_call(c.peer_id(), CallMode::FullDuplex).is_err());

    // The middle device leaves: C is lost to A along with B.
    let ends: Vec<(usize, u32)> =
        radio.ends.lock().unwrap().keys().copied().filter(|(n, _)| *n == 1).collect();
    let nodes = radio.nodes.lock().unwrap().clone();
    for (n, link) in ends {
        let peer_end = radio.ends.lock().unwrap().remove(&(n, link));
        if let Some((pn, pl)) = peer_end {
            radio.ends.lock().unwrap().remove(&(pn, pl));
            nodes[pn].link_closed(pl);
        }
        nodes[n].link_closed(link);
    }
    wait_until("A loses B and C", Duration::from_secs(10), || {
        peer_kind(&a, b.peer_id()).is_none() && peer_kind(&a, c.peer_id()).is_none()
    });
}

// ---------------------------------------------------------------------------
// LoRa: a fake Meshtastic mesh
// ---------------------------------------------------------------------------

/// Radios on one LoRa channel that all hear each other, speaking the Meshtastic client API as
/// firmware does: the config download, queue reports after each packet, unicasts only to their
/// addressee (retried up to 3 times, as with want_ack), broadcasts to all, our own packets never
/// echoed back. `drop_every`: lose every n-th packet on the air.
struct FakeMesh {
    /// (node, radio id on that node, Meshtastic node number)
    radios: Mutex<Vec<(Arc<Node>, u32, u32)>>,
    drop_every: u32,
    aired: std::sync::atomic::AtomicU32,
    packets: std::sync::atomic::AtomicU32,
    /// Radios that accept packets but put nothing on the air.
    broken: Mutex<std::collections::HashSet<usize>>,
}

struct MeshPort {
    mesh: Arc<FakeMesh>,
    me: usize,
}

impl FakeMesh {
    fn new(drop_every: u32) -> Arc<Self> {
        Arc::new(Self {
            radios: Mutex::new(Vec::new()),
            drop_every,
            aired: Default::default(),
            packets: Default::default(),
            broken: Mutex::default(),
        })
    }

    /// Connects a radio to `node` (as its platform would) under `radio_id`.
    fn attach(self: &Arc<Self>, node: &Arc<Node>, radio_id: u32) {
        let me = {
            let mut r = self.radios.lock().unwrap();
            let num = 0x1000 + r.len() as u32;
            r.push((node.clone(), radio_id, num));
            r.len() - 1
        };
        node.set_radio_delegate(Arc::new(MeshPort { mesh: self.clone(), me }));
        node.radio_attached(radio_id, "Fake T-Beam");
    }

    fn on_air(&self) -> bool {
        let n = self.aired.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        self.drop_every == 0 || !n.is_multiple_of(self.drop_every)
    }
}

impl RadioDelegate for MeshPort {
    fn write_to_radio(&self, _radio_id: u32, data: Vec<u8>) -> bool {
        let radios = self.mesh.radios.lock().unwrap().clone();
        let (node, radio, num) = radios[self.me].clone();
        let (want, packet) = fake_radio::decode_to_radio(&data);
        if let Some(id) = want {
            node.radio_data(radio, fake_radio::my_info(num));
            node.radio_data(radio, fake_radio::queue_status(4));
            node.radio_data(radio, fake_radio::config_complete(id));
        }
        if let Some(p) = packet {
            self.mesh.packets.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            node.radio_data(radio, fake_radio::queue_status(4));
            if self.mesh.broken.lock().unwrap().contains(&self.me) {
                return true;
            }
            for (i, (other, oradio, onum)) in radios.iter().enumerate() {
                if i == self.me || (p.to != BROADCAST && p.to != *onum) {
                    continue;
                }
                let tries = if p.want_ack { 4 } else { 1 };
                if (0..tries).any(|_| self.mesh.on_air()) {
                    other.radio_data(*oradio, fake_radio::packet(num, p.to, &p.payload));
                }
            }
        }
        true
    }
}

fn peer_of(node: &Node, id: &str) -> Option<PeerInfo> {
    node.list_peers().into_iter().find(|p| p.peer_id == id)
}

#[test]
fn lora_bridges_two_wifi_sites() {
    let mesh = FakeMesh::new(0);
    let (a, ra) = start_new("SiteA");
    let (x, rx) = start_new("RadioX");
    let (y, ry) = start_new("RadioY");
    let (b, rb) = start_new("SiteB");
    let (x, y) = (Arc::new(x), Arc::new(y));
    // A ⇄ Wi-Fi ⇄ X ~ LoRa ~ Y ⇄ Wi-Fi ⇄ B
    a.register_external_peer("127.0.0.1", x.port()).unwrap();
    b.register_external_peer("127.0.0.1", y.port()).unwrap();
    mesh.attach(&x, 1);
    mesh.attach(&y, 7);

    wait_until("X and Y hear each other on LoRa", Duration::from_secs(15), || {
        peer_kind(&x, y.peer_id()) == Some((1, LinkKind::Lora)) && peer_kind(&y, x.peer_id()) == Some((1, LinkKind::Lora))
    });
    let st = x.radio_status();
    assert_eq!((st.len(), st[0].ready, st[0].lora_peers), (1, true, 1));
    wait_until("B sees A across LoRa, three hops", Duration::from_secs(40), || {
        peer_of(&b, a.peer_id()).is_some_and(|p| p.hop_count == 3 && p.slow_route && p.link_kind == LinkKind::Relayed)
    });
    wait_until("A sees B across LoRa", Duration::from_secs(40), || {
        peer_of(&a, b.peer_id()).is_some_and(|p| p.hop_count == 3 && p.slow_route)
    });
    assert!(peer_of(&a, x.peer_id()).is_some_and(|p| !p.slow_route && p.link_kind == LinkKind::Ip));
    assert!(peer_of(&y, x.peer_id()).is_some_and(|p| p.slow_route));

    // End-to-end encrypted DM through both radios, with its receipt.
    let id = a.send_direct_message(b.peer_id(), "hello from the other valley").unwrap();
    wait_until("B receives DM", Duration::from_secs(30), || {
        rb.messages.lock().unwrap().iter().any(|m| m.message_id == id && m.hops == 3 && !m.is_outgoing)
    });
    wait_until("A gets Delivered", Duration::from_secs(30), || {
        ra.statuses.lock().unwrap().iter().any(|(m, s)| m == &id && *s == DeliveryStatus::Delivered)
    });
    assert!(rx.messages.lock().unwrap().iter().chain(ry.messages.lock().unwrap().iter()).all(|m| m.message_id != id));

    // A broadcast crosses LoRa once and reaches everyone once.
    let before = mesh.packets.load(std::sync::atomic::Ordering::Relaxed);
    let bid = b.send_broadcast_message("EMERGENCY: bridge out").unwrap();
    wait_until("A receives broadcast", Duration::from_secs(20), || {
        ra.messages.lock().unwrap().iter().any(|m| m.message_id == bid)
    });
    thread::sleep(Duration::from_millis(800));
    for r in [&ra, &rx, &ry] {
        assert_eq!(r.messages.lock().unwrap().iter().filter(|m| m.message_id == bid).count(), 1);
    }
    let aired = mesh.packets.load(std::sync::atomic::Ordering::Relaxed) - before;
    assert!(aired <= 3, "one broadcast on the air, not one per node ({aired} packets)");

    // Text only, and short.
    assert_eq!(a.start_call(b.peer_id(), CallMode::FullDuplex), Err(TerraLinkError::VoiceNeedsWifi));
    assert_eq!(x.start_call(y.peer_id(), CallMode::PushToTalk), Err(TerraLinkError::VoiceNeedsWifi));
    assert_eq!(a.send_direct_message(b.peer_id(), &"x".repeat(1500)), Err(TerraLinkError::TooLongForLora));
    assert_eq!(a.send_voice_message(b.peer_id(), &speech(2.0)).map(|_| ()), Err(TerraLinkError::VoiceNeedsWifi));
    assert!(a.send_direct_message(x.peer_id(), &"x".repeat(1500)).is_ok(), "Wi-Fi peers take long texts");

    // The radio goes away: everything behind it goes with it.
    x.radio_detached(1);
    wait_until("X loses Y and B", Duration::from_secs(10), || {
        peer_kind(&x, y.peer_id()).is_none() && peer_kind(&x, b.peer_id()).is_none()
    });
    assert!(x.radio_status().is_empty());
}

#[test]
fn lora_delivers_through_packet_loss() {
    // Every 5th packet lost on the air; the firmware retries unicasts, broadcasts aren't.
    let mesh = FakeMesh::new(5);
    let (x, _) = start_new("LossyX");
    let (y, ry) = start_new("LossyY");
    let (x, y) = (Arc::new(x), Arc::new(y));
    mesh.attach(&x, 1);
    mesh.attach(&y, 1);
    wait_until("X and Y meet on LoRa", Duration::from_secs(20), || {
        peer_kind(&x, y.peer_id()) == Some((1, LinkKind::Lora)) && peer_kind(&y, x.peer_id()) == Some((1, LinkKind::Lora))
    });
    let ids: Vec<String> =
        (0..3).map(|i| x.send_direct_message(y.peer_id(), &format!("message {i} ").repeat(20)).unwrap()).collect();
    wait_until("Y receives all three", Duration::from_secs(60), || {
        let got = ry.messages.lock().unwrap();
        ids.iter().all(|id| got.iter().any(|m| &m.message_id == id))
    });
}

#[test]
fn pinned_site_reconnects_after_the_far_end_restarts() {
    let (a, _) = start("PinAlpha");
    let dir = std::env::temp_dir().join(format!("tl-test-PinBravo-{}", uuid_like()));
    let dir = dir.to_string_lossy().into_owned();
    let (b, _) = start_in("PinBravo", &dir, 0, "0.0.1");
    let (port, bid) = (b.port(), b.peer_id().to_string());
    assert_eq!(a.add_pinned_site("10.0.0", port, "Hill"), Err(TerraLinkError::InvalidInput));
    a.add_pinned_site("127.0.0.1", port, "Hill site").unwrap();
    wait_until("A reaches B", Duration::from_secs(10), || peer_kind(&a, &bid) == Some((1, LinkKind::Ip)));
    wait_until("pin shows connected", Duration::from_secs(10), || {
        a.pinned_sites().first().is_some_and(|s| s.connected && s.peer_id == bid && s.label == "Hill site")
    });

    // B restarts and knows nobody; A dials it again by itself.
    b.stop();
    drop(b);
    let (b, _) = start_in("PinBravo", &dir, port, "0.0.1");
    assert_eq!((b.port(), b.peer_id()), (port, bid.as_str()));
    wait_until("restarted B hears from A", Duration::from_secs(45), || peer_kind(&b, a.peer_id()).is_some());

    a.remove_pinned_site("127.0.0.1", port);
    assert!(a.pinned_sites().is_empty());
}

#[test]
fn caller_hears_when_the_callee_rings() {
    let tmp = |n: &str| std::env::temp_dir().join(format!("tl-test-{n}-{}", uuid_like())).to_string_lossy().into_owned();
    // Both on 0.5.2: the callee says it is ringing.
    let (a, ra) = start_in("Alpha", &tmp("Alpha"), 0, "0.5.2");
    let (b, rb) = start_in("Bravo", &tmp("Bravo"), 0, "0.5.2");
    // An older callee never says so.
    let (c, rc) = start("Charlie");
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    a.register_external_peer("127.0.0.1", c.port()).unwrap();
    wait_until("A sees B and C directly", Duration::from_secs(10), || {
        let p = a.list_peers();
        [b.peer_id(), c.peer_id()].iter().all(|id| p.iter().any(|x| x.peer_id == *id && x.hop_count == 1))
    });
    let states = |r: &Recorder| r.calls.lock().unwrap().iter().map(|(_, s)| *s).collect::<Vec<_>>();

    a.start_call(b.peer_id(), CallMode::FullDuplex).unwrap();
    wait_until("A hears B ringing", Duration::from_secs(10), || states(&ra).contains(&CallState::RingingRemote));
    assert!(states(&rb).contains(&CallState::RingingIncoming));
    b.accept_call().unwrap();
    wait_until("A connected", Duration::from_secs(10), || states(&ra).contains(&CallState::Connected));
    assert_eq!(
        states(&ra),
        vec![CallState::RingingOutgoing, CallState::RingingRemote, CallState::Connected],
        "ringing is reported once, between calling and connected"
    );
    a.end_call();
    wait_until("B sees Ended", Duration::from_secs(10), || states(&rb).contains(&CallState::Ended));

    // The older callee: the invite reaching it counts as ringing.
    ra.calls.lock().unwrap().clear();
    a.start_call(c.peer_id(), CallMode::PushToTalk).unwrap();
    wait_until("C rings", Duration::from_secs(10), || states(&rc).contains(&CallState::RingingIncoming));
    wait_until("A shows C ringing", Duration::from_secs(10), || states(&ra).contains(&CallState::RingingRemote));
    a.end_call();
}

#[test]
fn a_stopping_neighbour_leaves_at_once() {
    let tmp = |n: &str| std::env::temp_dir().join(format!("tl-test-{n}-{}", uuid_like())).to_string_lossy().into_owned();
    let sees = |n: &Node, id: &str| n.list_peers().iter().any(|p| p.peer_id == id);

    // On 0.5.2 a stopping node says goodbye.
    let (a, _ra) = start_in("Alpha", &tmp("Alpha"), 0, "0.5.2");
    let (b, _rb) = start_in("Bravo", &tmp("Bravo"), 0, "0.5.2");
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_until("A and B see each other", Duration::from_secs(10), || sees(&a, b.peer_id()) && sees(&b, a.peer_id()));
    let bid = b.peer_id().to_string();
    b.stop();
    // Well inside the 15 s it takes a silent neighbour to time out.
    wait_until("A drops B after its goodbye", Duration::from_secs(3), || !sees(&a, &bid));

    // An older node can't be told goodbye: its link to the stopped node closes, the reconnect is
    // refused, and that drops it just as quickly.
    let (c, _rc) = start("Charlie");
    let (d, _rd) = start_in("Delta", &tmp("Delta"), 0, "0.5.2");
    c.register_external_peer("127.0.0.1", d.port()).unwrap();
    wait_until("C and D see each other", Duration::from_secs(10), || sees(&c, d.peer_id()) && sees(&d, c.peer_id()));
    let did = d.peer_id().to_string();
    d.stop();
    wait_until("C drops D after a refused reconnect", Duration::from_secs(5), || !sees(&c, &did));
}

/// Queues `n` messages from A to B before they know each other, then connects them and waits until
/// all arrive and turn Delivered. Returns the ids in sending order and in arrival order.
fn deliver_queued(a: &Node, ra: &Recorder, b: &Node, rb: &Recorder, n: usize) -> (Vec<String>, Vec<String>) {
    let sent: Vec<String> = (0..n).map(|i| a.send_direct_message(b.peer_id(), &format!("queued {i}")).unwrap()).collect();
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_until("B receives every queued message", Duration::from_secs(15), || rb.messages.lock().unwrap().len() == n);
    wait_until("A sees every message Delivered", Duration::from_secs(15), || {
        let st = ra.statuses.lock().unwrap();
        sent.iter().all(|id| st.iter().any(|(m, s)| m == id && *s == DeliveryStatus::Delivered))
    });
    let arrived = rb.messages.lock().unwrap().iter().map(|m| m.message_id.clone()).collect();
    (sent, arrived)
}

#[test]
fn queued_messages_go_together_to_newer_peers() {
    let tmp = |n: &str| std::env::temp_dir().join(format!("tl-test-{n}-{}", uuid_like())).to_string_lossy().into_owned();
    // On 0.5.3 they travel as one batch, so they also arrive in the order they were written.
    let (a, ra) = start_in("Alpha", &tmp("Alpha"), 0, "0.5.3");
    let (b, rb) = start_in("Bravo", &tmp("Bravo"), 0, "0.5.3");
    let (sent, arrived) = deliver_queued(&a, &ra, &b, &rb, 8);
    assert_eq!(arrived, sent, "a batch keeps its order");
    a.stop();
    b.stop();

    // An older peer still gets them one by one.
    let (c, rc) = start_in("Charlie", &tmp("Charlie"), 0, "0.5.3");
    let (d, rd) = start_in("Delta", &tmp("Delta"), 0, "0.5.2");
    let (mut sent, mut arrived) = deliver_queued(&c, &rc, &d, &rd, 8);
    sent.sort();
    arrived.sort();
    assert_eq!(arrived, sent);
    c.stop();
    d.stop();
}

#[test]
fn messages_lost_on_a_dying_path_go_again_on_the_new_one() {
    let radio = Radio::new();
    let (a, ra) = start("Alpha");
    let (b, rb) = start("Bravo");
    let (a, b) = (radio.add(a), radio.add(b));
    radio.connect(0, 1, 1);
    wait_until("A sees B over Bluetooth", Duration::from_secs(10), || {
        peer_kind(&a, b.peer_id()) == Some((1, LinkKind::Bluetooth))
    });
    // Warm up the session so the message itself is what gets lost.
    let first = a.send_direct_message(b.peer_id(), "hello").unwrap();
    wait_until("first message Delivered", Duration::from_secs(10), || {
        ra.statuses.lock().unwrap().iter().any(|(m, s)| m == &first && *s == DeliveryStatus::Delivered)
    });

    // The Bluetooth path dies silently: the message goes out and vanishes.
    radio.muted.store(true, std::sync::atomic::Ordering::Relaxed);
    let id = a.send_direct_message(b.peer_id(), "lost on the way").unwrap();
    wait_until("A thinks it was sent", Duration::from_secs(5), || {
        ra.statuses.lock().unwrap().iter().any(|(m, s)| m == &id && *s == DeliveryStatus::Sent)
    });
    thread::sleep(Duration::from_millis(500));
    assert!(!rb.messages.lock().unwrap().iter().any(|m| m.message_id == id));

    // Wi-Fi reaches B: the message goes again at once, not at its retry 10 s later.
    radio.muted.store(false, std::sync::atomic::Ordering::Relaxed);
    let switched = Instant::now();
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_until("B gets it over Wi-Fi", Duration::from_secs(5), || {
        rb.messages.lock().unwrap().iter().any(|m| m.message_id == id)
    });
    assert!(switched.elapsed() < Duration::from_secs(5));
    wait_until("A gets Delivered", Duration::from_secs(5), || {
        ra.statuses.lock().unwrap().iter().any(|(m, s)| m == &id && *s == DeliveryStatus::Delivered)
    });
}

#[test]
fn diagnostics_show_routes_and_why_peers_left() {
    let tmp = |n: &str| std::env::temp_dir().join(format!("tl-test-{n}-{}", uuid_like())).to_string_lossy().into_owned();
    let (a, _ra) = start_in("Alpha", &tmp("Alpha"), 0, "0.5.2");
    let (b, _rb) = start_in("Bravo", &tmp("Bravo"), 0, "0.5.2");
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_until("A sees B", Duration::from_secs(10), || a.list_peers().iter().any(|p| p.peer_id == b.peer_id()));
    let d = a.diagnostics();
    let pb = d.peers.iter().find(|p| p.peer_id == b.peer_id()).unwrap();
    assert!(pb.present);
    assert_eq!(pb.route, format!("Wi-Fi 127.0.0.1:{}", b.port()));
    assert_eq!(pb.signal_bars, 3);
    assert!(d.report.contains("Bravo") && d.report.contains("3/3 bars"), "{}", d.report);

    let bid = b.peer_id().to_string();
    b.stop();
    wait_until("A drops B", Duration::from_secs(5), || !a.list_peers().iter().any(|p| p.peer_id == bid));
    let d = a.diagnostics();
    let pb = d.peers.iter().find(|p| p.peer_id == bid).unwrap();
    assert!(!pb.present);
    assert_eq!((pb.display_name.as_str(), pb.note.as_str()), ("Bravo", "said goodbye (its app stopped)"));
    assert!(d.report.contains("Recently lost"), "{}", d.report);
}

#[test]
fn read_receipts_reach_newer_senders_who_want_them() {
    let tmp = |n: &str| std::env::temp_dir().join(format!("tl-test-{n}-{}", uuid_like())).to_string_lossy().into_owned();
    let dir_b = tmp("Bravo");
    let (a, ra) = start_in("Alpha", &tmp("Alpha"), 0, "0.5.3");
    let (b, _rb) = start_in("Bravo", &dir_b, 0, "0.5.3");
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    let status = |r: &Recorder, id: &str, s: DeliveryStatus| r.statuses.lock().unwrap().iter().any(|(m, x)| m == id && *x == s);
    let id = a.send_direct_message(b.peer_id(), "read me").unwrap();
    wait_until("Delivered", Duration::from_secs(10), || status(&ra, &id, DeliveryStatus::Delivered));
    assert_eq!(b.unread_counts(), vec![terralink_core::UnreadCount { peer_id: Some(a.peer_id().into()), count: 1, group_id: None }]);

    // Unread counts survive a restart.
    let (bid, bport) = (b.peer_id().to_string(), b.port());
    b.stop();
    drop(b);
    let (b, _rb) = start_in("Bravo", &dir_b, bport, "0.5.3");
    assert_eq!(b.peer_id(), bid);
    assert_eq!(b.unread_counts().len(), 1);

    b.register_external_peer("127.0.0.1", a.port()).unwrap();
    b.mark_read(Some(a.peer_id()));
    assert!(b.unread_counts().is_empty());
    wait_until("A sees Read", Duration::from_secs(10), || status(&ra, &id, DeliveryStatus::Read));
    assert_eq!(a.history(Some(&bid), 1)[0].status, DeliveryStatus::Read);

    // With receipts off, B reads without telling.
    b.set_read_receipts(false);
    let id2 = a.send_direct_message(&bid, "quietly").unwrap();
    wait_until("Delivered again", Duration::from_secs(10), || status(&ra, &id2, DeliveryStatus::Delivered));
    b.mark_read(Some(a.peer_id()));
    thread::sleep(Duration::from_secs(2));
    assert!(!status(&ra, &id2, DeliveryStatus::Read));
    assert!(!b.read_receipts());
}

// ---------------------------------------------------------------------------
// Groups, group calls and calls through relays (0.7.0)
// ---------------------------------------------------------------------------

/// Nodes on loopback, each linked to the next: a chain.
fn chain(names: &[&str], app: &str) -> Vec<(Arc<Node>, Arc<Recorder>)> {
    let nodes: Vec<(Arc<Node>, Arc<Recorder>)> = names
        .iter()
        .map(|n| {
            let dir = std::env::temp_dir().join(format!("tl-test-{}-{}", n, uuid_like()));
            let (node, rec) = start_in(n, &dir.to_string_lossy(), 0, app);
            (Arc::new(node), rec)
        })
        .collect();
    for w in nodes.windows(2) {
        w[1].0.register_external_peer("127.0.0.1", w[0].0.port()).unwrap();
    }
    nodes
}

fn hops_to(node: &Node, id: &str) -> Option<u8> {
    node.list_peers().into_iter().find(|p| p.peer_id == id).map(|p| p.hop_count)
}

/// Waits until `n` reaches `id` in `hops`.
fn wait_hops(n: &Node, id: &str, hops: u8) {
    wait_until(&format!("route of {hops} hops"), Duration::from_secs(15), || hops_to(n, id) == Some(hops));
}

/// Waits until `a` and `b` reach each other in `hops`.
fn wait_both(a: &Node, b: &Node, hops: u8) {
    wait_hops(a, b.peer_id(), hops);
    wait_hops(b, a.peer_id(), hops);
}

fn trust(n: &Node, others: &[&Arc<Node>]) {
    for o in others {
        n.set_peer_trusted(o.peer_id(), true).unwrap();
    }
}

fn member_count(r: &Recorder, gid: &str) -> usize {
    r.group(gid).map(|g| g.members.len()).unwrap_or(0)
}

#[test]
fn group_chat_floods_to_members_only_and_rotates_keys() {
    let v = chain(&["GrpAlpha", "GrpBravo", "GrpCharlie"], "0.7.0");
    let ((a, ra), (b, rb), (c, rc)) = (&v[0], &v[1], &v[2]);
    wait_hops(a, c.peer_id(), 2);

    // Groups are for trusted peers.
    assert_eq!(a.create_group("Team", &[c.peer_id().to_string()]).unwrap_err(), TerraLinkError::InvalidInput);
    trust(a, &[b, c]);
    let g = a.create_group("Team", &[c.peer_id().to_string()]).unwrap();
    assert!(g.is_admin && g.members.len() == 2 && g.members[0].peer_id == a.peer_id());
    let gid = g.group_id.clone();
    wait_until("C joins", Duration::from_secs(15), || member_count(rc, &gid) == 2);
    assert!(!rc.group(&gid).unwrap().is_admin);
    assert_eq!(c.list_groups().len(), 1);

    // A message crosses B, which relays it but can't read it.
    let m1 = a.send_group_message(&gid, "hello team").unwrap();
    wait_until("C receives the group message", Duration::from_secs(15), || rc.got(&m1));
    let got = rc.messages.lock().unwrap().iter().find(|m| m.message_id == m1).cloned().unwrap();
    assert_eq!((got.group_id.as_deref(), got.sender_id.as_str(), got.hops), (Some(gid.as_str()), a.peer_id(), 2));
    assert!(!rb.got(&m1), "a relay outside the group reads nothing");
    assert!(c.history(None, 10).is_empty(), "not in the Emergency Channel");
    assert_eq!(c.group_history(&gid, None, 10).len(), 1);
    // Only the admin manages members.
    assert_eq!(c.add_group_members(&gid, &[b.peer_id().to_string()]).unwrap_err(), TerraLinkError::NotGroupAdmin);

    // B joins, and everyone hears everyone.
    a.add_group_members(&gid, &[b.peer_id().to_string()]).unwrap();
    wait_until("B joins and C sees three members", Duration::from_secs(15), || {
        member_count(rb, &gid) == 3 && member_count(rc, &gid) == 3
    });
    let m2 = c.send_group_message(&gid, "from the far end").unwrap();
    wait_until("A and B receive C's message", Duration::from_secs(15), || ra.got(&m2) && rb.got(&m2));

    // C is removed: a new key, which C never gets.
    a.remove_group_member(&gid, c.peer_id()).unwrap();
    wait_until("C is told", Duration::from_secs(15), || rc.groups_removed.lock().unwrap().contains(&gid));
    wait_until("B has the new key", Duration::from_secs(15), || member_count(rb, &gid) == 2);
    assert!(c.list_groups()[0].left);
    assert!(c.send_group_message(&gid, "still here?").is_err());
    let m3 = a.send_group_message(&gid, "after the change").unwrap();
    wait_until("B receives under the new key", Duration::from_secs(15), || rb.got(&m3));
    thread::sleep(Duration::from_millis(500));
    assert!(!rc.got(&m3), "a removed member reads nothing new");
    assert_eq!(c.group_history(&gid, None, 10).len(), 2, "but keeps the history");

    // B leaves; the admin sees it.
    b.leave_group(&gid).unwrap();
    wait_until("A sees B leave", Duration::from_secs(15), || member_count(ra, &gid) == 1);
}

#[test]
fn group_messages_never_reach_older_neighbours() {
    // Old — A — C: the 0.6.0 node would drop its link on a body it doesn't know.
    let v = chain(&["NewAlpha7", "NewCharlie7"], "0.7.0");
    let ((a, _), (c, rc)) = (&v[0], &v[1]);
    let (old, rold) = start_bt("OldDelta6");
    old.register_external_peer("127.0.0.1", a.port()).unwrap();
    wait_hops(a, old.peer_id(), 1);
    wait_hops(a, c.peer_id(), 1);
    trust(a, &[c]);
    let gid = a.create_group("New only", &[c.peer_id().to_string()]).unwrap().group_id;
    wait_until("C joins", Duration::from_secs(15), || member_count(rc, &gid) == 2);
    for i in 0..3 {
        let id = a.send_group_message(&gid, &format!("msg {i}")).unwrap();
        wait_until("C receives", Duration::from_secs(15), || rc.got(&id));
    }
    // The old node's link stays up and carries a DM.
    let dm = a.send_direct_message(old.peer_id(), "still friends").unwrap();
    wait_until("old node gets the DM", Duration::from_secs(15), || rold.got(&dm));
    assert_eq!(hops_to(&old, a.peer_id()), Some(1));
    assert!(rold.messages.lock().unwrap().iter().all(|m| m.group_id.is_none()));
}

#[test]
fn a_member_offline_at_creation_gets_the_group_when_it_appears() {
    let (a, ra) = start_v7("LateAlpha");
    let (c, rc) = start_v7("LateCharlie");
    a.set_peer_trusted(c.peer_id(), true).unwrap();
    let gid = a.create_group("Later", &[c.peer_id().to_string()]).unwrap().group_id;
    thread::sleep(Duration::from_millis(500));
    assert!(rc.groups.lock().unwrap().is_empty());
    c.register_external_peer("127.0.0.1", a.port()).unwrap();
    wait_until("C gets the group", Duration::from_secs(20), || member_count(&rc, &gid) == 2);
    let id = a.send_group_message(&gid, "welcome").unwrap();
    wait_until("C reads it", Duration::from_secs(15), || rc.got(&id));
    assert!(ra.got(&id));
}

/// A node that can be stopped and started again from the same folder.
fn start_at(name: &str, dir: &str) -> (Arc<Node>, Arc<Recorder>) {
    let (n, r) = start_in(name, dir, 0, "0.8.4");
    (Arc::new(n), r)
}

fn temp_dir(name: &str) -> String {
    std::env::temp_dir().join(format!("tl-test-{}-{}", name, uuid_like())).to_string_lossy().into_owned()
}

#[test]
fn a_group_whose_owner_is_gone_can_be_deleted() {
    let dir = temp_dir("GoneBravo");
    let (a, ra) = start_at("GoneAlpha", &temp_dir("GoneAlpha"));
    let (b, rb) = start_at("GoneBravo", &dir);
    let (c, rc) = start_at("GoneCharlie", &temp_dir("GoneCharlie"));
    b.register_external_peer("127.0.0.1", a.port()).unwrap();
    c.register_external_peer("127.0.0.1", a.port()).unwrap();
    c.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_both(&a, &b, 1);
    wait_both(&a, &c, 1);
    let gid = make_group(&[(a.clone(), ra), (b.clone(), rb.clone()), (c.clone(), rc.clone())]);
    let m = a.send_group_message(&gid, "bye").unwrap();
    wait_until("B has history", Duration::from_secs(15), || rb.got(&m));

    // The owner uninstalls: nobody is told.
    a.stop();
    wait_until("the owner is gone", Duration::from_secs(60), || hops_to(&b, a.peer_id()).is_none());
    // The others still talk without the owner.
    let m = c.send_group_message(&gid, "anyone?").unwrap();
    wait_until("B hears C", Duration::from_secs(15), || rb.got(&m));

    b.delete_group(&gid).unwrap();
    assert!(b.list_groups().is_empty() && b.group_info(&gid).is_none());
    assert!(b.group_history(&gid, None, 10).is_empty());
    assert_eq!(rb.groups_removed.lock().unwrap().as_slice(), std::slice::from_ref(&gid));
    assert_eq!(b.delete_group(&gid).unwrap_err(), TerraLinkError::GroupNotFound);
    // C keeps its copy, and B no longer gets what is said there.
    let m = c.send_group_message(&gid, "still here").unwrap();
    thread::sleep(Duration::from_millis(800));
    assert!(!rb.got(&m));
    assert!(!c.list_groups()[0].left);

    b.stop();
    drop(b);
    let (b, _) = start_at("GoneBravo", &dir);
    assert!(b.list_groups().is_empty(), "still gone after a restart");
}

#[test]
fn a_deleted_group_stays_deleted_until_the_owner_invites_again() {
    let (da, db) = (temp_dir("BackAlpha"), temp_dir("BackBravo"));
    let (a, ra) = start_at("BackAlpha", &da);
    let (b, rb) = start_at("BackBravo", &db);
    b.register_external_peer("127.0.0.1", a.port()).unwrap();
    wait_both(&a, &b, 1);
    let gid = make_group(&[(a.clone(), ra), (b.clone(), rb)]);
    a.stop();
    wait_until("the owner is away", Duration::from_secs(60), || hops_to(&b, a.peer_id()).is_none());
    drop(a);
    b.delete_group(&gid).unwrap();
    b.stop();
    drop(b);

    // The owner changes the group before meeting B again, who has restarted too.
    let (a, ra) = start_at("BackAlpha", &da);
    a.rename_group(&gid, "Renamed").unwrap();
    let (b, rb) = start_at("BackBravo", &db);
    b.register_external_peer("127.0.0.1", a.port()).unwrap();
    wait_until("the owner hears that B left", Duration::from_secs(30), || member_count(&ra, &gid) == 1);
    thread::sleep(Duration::from_secs(1));
    assert!(b.list_groups().is_empty() && rb.groups.lock().unwrap().is_empty(), "it never came back");

    // A new invitation is welcome.
    a.add_group_members(&gid, &[b.peer_id().to_string()]).unwrap();
    wait_until("B is in again", Duration::from_secs(30), || member_count(&rb, &gid) == 2);
    let m = a.send_group_message(&gid, "welcome back").unwrap();
    wait_until("B reads it", Duration::from_secs(15), || rb.got(&m));
}

#[test]
fn a_member_away_when_the_owner_ends_the_group_hears_of_it_later() {
    let db = temp_dir("EndBravo");
    let (a, ra) = start_at("EndAlpha", &temp_dir("EndAlpha"));
    let (b, rb) = start_at("EndBravo", &db);
    b.register_external_peer("127.0.0.1", a.port()).unwrap();
    wait_both(&a, &b, 1);
    let gid = make_group(&[(a.clone(), ra), (b.clone(), rb)]);
    b.stop();
    wait_until("B is away", Duration::from_secs(60), || hops_to(&a, b.peer_id()).is_none());
    drop(b);
    a.delete_group(&gid).unwrap();
    assert!(a.list_groups().is_empty());

    let (b, rb) = start_at("EndBravo", &db);
    assert!(!b.list_groups()[0].left);
    b.register_external_peer("127.0.0.1", a.port()).unwrap();
    wait_until("B is told", Duration::from_secs(30), || rb.groups_removed.lock().unwrap().contains(&gid));
    assert!(b.list_groups()[0].left, "B keeps the history until it deletes the group");
    b.delete_group(&gid).unwrap();
    assert!(b.list_groups().is_empty());
}

/// A group of `nodes[0]` (admin) with all the others, known to all of them.
fn make_group(nodes: &[(Arc<Node>, Arc<Recorder>)]) -> String {
    let (a, _) = &nodes[0];
    let others: Vec<&Arc<Node>> = nodes[1..].iter().map(|(n, _)| n).collect();
    trust(a, &others);
    let ids: Vec<String> = others.iter().map(|n| n.peer_id().to_string()).collect();
    let gid = a.create_group("Callers", &ids).unwrap().group_id;
    for (_, r) in &nodes[1..] {
        wait_until("member joins", Duration::from_secs(20), || member_count(r, &gid) == nodes.len());
    }
    gid
}

fn accept_when_ringing(n: &Node, r: &Recorder) {
    wait_until("rings", Duration::from_secs(15), || r.saw(CallState::RingingIncoming));
    n.accept_call().unwrap();
}

#[test]
fn group_call_host_mixes_everyone_for_everyone() {
    // B — A — C: A hosts; B and C only reach each other through A.
    let (a, ra) = start_v7("HostAlpha");
    let (b, rb) = start_v7("MemberBravo");
    let (c, rc) = start_v7("MemberCharlie");
    b.register_external_peer("127.0.0.1", a.port()).unwrap();
    c.register_external_peer("127.0.0.1", a.port()).unwrap();
    let v = vec![(Arc::new(a), ra), (Arc::new(b), rb), (Arc::new(c), rc)];
    wait_hops(&v[1].0, v[2].0.peer_id(), 2);
    let gid = make_group(&v);
    let ((a, ra), (b, rb), (c, rc)) = (&v[0], &v[1], &v[2]);
    assert!(ra.group(&gid).unwrap().can_call);

    a.start_group_call(&gid, CallMode::FullDuplex).unwrap();
    accept_when_ringing(b, rb);
    accept_when_ringing(c, rc);
    assert!(rb.call_groups.lock().unwrap().iter().all(|g| g.as_deref() == Some(gid.as_str())));
    wait_until("everyone sees three in the call", Duration::from_secs(15), || {
        [ra, rb, rc].iter().all(|r| r.participants.lock().unwrap().last().is_some_and(|p| p.len() == 3))
    });
    assert_eq!(rc.participants.lock().unwrap().last().unwrap()[0], a.peer_id(), "the host first");
    let stats = a.call_stats().unwrap();
    assert_eq!((stats.group_id.as_deref(), stats.participants.len()), (Some(gid.as_str()), 3));

    // B talks: A hears B, and C hears B through A's mix.
    talk(&[(a, false), (b, false), (c, false)], 20);
    let heard = talk(&[(a, false), (b, true), (c, false)], 80);
    assert!(heard[0] > 0.0 && heard[2] > 0.0, "A and C hear B ({heard:?})");
    // B doesn't hear itself back.
    let echo = heard[1];
    assert!(echo < heard[2] / 20.0, "B hears no echo of itself ({heard:?})");
    // C talks: B hears C.
    talk(&[(a, false), (b, false), (c, false)], 20);
    let heard = talk(&[(a, false), (b, false), (c, true)], 80);
    assert!(heard[0] > 0.0 && heard[1] > 0.0, "A and B hear C ({heard:?})");

    // B hangs up: A and C carry on.
    b.end_call();
    wait_until("B ends", Duration::from_secs(10), || rb.saw(CallState::Ended));
    wait_until("C sees two left", Duration::from_secs(15), || {
        rc.participants.lock().unwrap().last().is_some_and(|p| p.len() == 2)
    });
    assert!(a.call_stats().is_some() && c.call_stats().is_some());
    let heard = talk(&[(a, true), (b, false), (c, false)], 50);
    assert!(heard[2] > 0.0, "C still hears A ({heard:?})");

    // The host hangs up: the call ends for everyone, with one entry in the group's history.
    a.end_call();
    wait_until("C ends", Duration::from_secs(10), || rc.saw(CallState::Ended));
    let rec = c.group_history(&gid, None, 10).into_iter().rev().find_map(|m| m.call).expect("call record");
    assert_eq!(rec.outcome, CallOutcome::Completed);
    assert!(a.group_history(&gid, None, 10).iter().any(|m| m.call.is_some()));
}

#[test]
fn group_walkie_talkie_shows_who_talks() {
    let (a, ra) = start_v7("PttHost");
    let (b, rb) = start_v7("PttBravo");
    let (c, rc) = start_v7("PttCharlie");
    b.register_external_peer("127.0.0.1", a.port()).unwrap();
    c.register_external_peer("127.0.0.1", a.port()).unwrap();
    let v = vec![(Arc::new(a), ra), (Arc::new(b), rb), (Arc::new(c), rc)];
    wait_hops(&v[0].0, v[2].0.peer_id(), 1);
    wait_hops(&v[0].0, v[1].0.peer_id(), 1);
    let gid = make_group(&v);
    let ((a, ra), (b, rb), (c, rc)) = (&v[0], &v[1], &v[2]);
    a.start_group_call(&gid, CallMode::PushToTalk).unwrap();
    accept_when_ringing(b, rb);
    accept_when_ringing(c, rc);
    wait_until("host connected to both", Duration::from_secs(15), || {
        ra.participants.lock().unwrap().last().is_some_and(|p| p.len() == 3)
    });

    // Nobody holds the button: nothing is heard.
    let heard = talk(&[(a, true), (b, true), (c, true)], 30);
    assert!(heard.iter().all(|e| *e < 10_000.0), "{heard:?}");

    b.set_ptt_transmitting(true);
    let b_id = b.peer_id().to_string();
    wait_until("A and C see B talking", Duration::from_secs(10), || {
        ra.ptt_from.lock().unwrap().last() == Some(&(b_id.clone(), true))
            && rc.ptt_from.lock().unwrap().last() == Some(&(b_id.clone(), true))
    });
    let heard = talk(&[(a, true), (b, true), (c, true)], 60);
    assert!(heard[0] > 0.0 && heard[2] > 0.0, "A and C hear B ({heard:?})");
    b.set_ptt_transmitting(false);
    wait_until("C sees B stop", Duration::from_secs(10), || {
        rc.ptt_from.lock().unwrap().last() == Some(&(b_id.clone(), false))
    });
}

#[test]
fn calls_and_walkie_talkie_go_through_relays() {
    let v = chain(&["RelayAlpha", "RelayBravo", "RelayCharlie"], "0.7.0");
    let ((a, ra), (b, rb), (c, rc)) = (&v[0], &v[1], &v[2]);
    wait_both(a, c, 2);
    wait_until("C callable through B", Duration::from_secs(10), || {
        a.list_peers().iter().any(|p| p.peer_id == c.peer_id() && p.status.can_call)
    });
    let info = a.list_peers().into_iter().find(|p| p.peer_id == c.peer_id()).unwrap();
    assert_eq!(info.status.route_label, "Via mesh · 2 hops · calls work");

    a.start_call(c.peer_id(), CallMode::FullDuplex).unwrap();
    accept_when_ringing(c, rc);
    wait_until("A connected", Duration::from_secs(10), || ra.saw(CallState::Connected));
    let heard = talk(&[(a, true), (b, false), (c, true)], 100);
    assert!(heard[0] > 0.0 && heard[2] > 0.0, "audio both ways through B ({heard:?})");
    assert_eq!(heard[1], 0.0, "B relays but hears nothing");
    assert!(b.call_stats().is_none() && rb.calls.lock().unwrap().is_empty());
    let (sa, sc) = (a.call_stats().unwrap(), c.call_stats().unwrap());
    println!("A {sa:?}\nC {sc:?}");
    assert_eq!((sa.transport.as_str(), sc.transport.as_str()), ("Wi-Fi · 2 hops", "Wi-Fi · 2 hops"));
    assert!(sa.packets_received > 50 && sc.packets_received > 50);
    a.end_call();
    wait_until("C ends", Duration::from_secs(10), || rc.saw(CallState::Ended));

    // Walkie-talkie through B.
    rc.calls.lock().unwrap().clear();
    ra.calls.lock().unwrap().clear();
    c.set_peer_trusted(a.peer_id(), true).unwrap();
    a.start_call(c.peer_id(), CallMode::PushToTalk).unwrap();
    accept_when_ringing(c, rc);
    wait_until("A connected again", Duration::from_secs(10), || ra.saw(CallState::Connected));
    talk(&[(a, true), (c, true)], 20);
    let idle = c.call_stats().unwrap().packets_received;
    let heard = talk(&[(a, true), (c, true)], 50);
    // Keepalives decode to silence (a few LSBs of codec noise at most).
    assert!(heard[1] < 10_000.0, "nothing heard before the button is held ({})", heard[1]);
    let keepalives = c.call_stats().unwrap().packets_received - idle;
    assert!(keepalives <= 4, "only keepalives between presses ({keepalives})");
    a.set_ptt_transmitting(true);
    wait_until("C sees A talking", Duration::from_secs(10), || rc.ptt.lock().unwrap().last() == Some(&true));
    let heard = talk(&[(a, true), (c, true)], 60);
    assert!(heard[1] > 0.0, "C hears A through B");
    a.set_ptt_transmitting(false);
    c.set_ptt_transmitting(true);
    wait_until("A sees C talking", Duration::from_secs(10), || ra.ptt.lock().unwrap().last() == Some(&true));
    let heard = talk(&[(a, true), (c, true)], 60);
    assert!(heard[0] > 0.0, "A hears C through B");
    c.set_ptt_transmitting(false);

    // The relay goes away: the call ends.
    b.stop();
    wait_until("both ends see the call end", Duration::from_secs(20), || {
        ra.saw(CallState::Ended) && rc.saw(CallState::Ended)
    });
}

#[test]
fn a_relayed_call_crosses_bluetooth_and_wifi() {
    // A —Bluetooth— B —Wi-Fi— C
    let radio = Radio::new();
    let (a, ra) = start_v7("MixAlpha");
    let (b, _) = start_v7("MixBravo");
    let (c, rc) = start_v7("MixCharlie");
    let (a, b) = (radio.add(a), radio.add(b));
    radio.connect(0, 1, 1);
    c.register_external_peer("127.0.0.1", b.port()).unwrap();
    let c = Arc::new(c);
    wait_both(&a, &c, 2);
    a.start_call(c.peer_id(), CallMode::FullDuplex).unwrap();
    accept_when_ringing(&c, &rc);
    wait_until("A connected", Duration::from_secs(10), || ra.saw(CallState::Connected));
    let heard = talk(&[(&a, true), (&c, true)], 100);
    assert!(heard[0] > 0.0 && heard[1] > 0.0, "audio both ways ({heard:?})");
    assert_eq!(a.call_stats().unwrap().transport, "Bluetooth · 2 hops");
    assert_eq!(c.call_stats().unwrap().transport, "Wi-Fi · 2 hops");
    a.end_call();
}

#[test]
fn relayed_calls_need_every_device_on_0_7_0_and_at_most_3_hops() {
    // An old relay.
    let (a, _) = start_v7("OldRelayAlpha");
    let (b, _) = start_bt("OldRelayBravo");
    let (c, rc) = start_v7("OldRelayCharlie");
    b.register_external_peer("127.0.0.1", a.port()).unwrap();
    c.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_hops(&a, c.peer_id(), 2);
    let info = a.list_peers().into_iter().find(|p| p.peer_id == c.peer_id()).unwrap();
    assert!(!info.status.can_call);
    assert_eq!(info.status.call_hint, "Calls through relays need TerraLink 0.7.0 or later on every device");
    assert!(a.start_call(c.peer_id(), CallMode::FullDuplex).is_err());
    thread::sleep(Duration::from_millis(300));
    assert!(rc.calls.lock().unwrap().is_empty());
    assert_eq!(hops_to(&a, b.peer_id()), Some(1), "the old relay stays linked");

    // Four hops is too far.
    let v = chain(&["FarA", "FarB", "FarC", "FarD", "FarE"], "0.7.0");
    let (a, e) = (&v[0].0, &v[4].0);
    wait_hops(a, e.peer_id(), 4);
    let info = a.list_peers().into_iter().find(|p| p.peer_id == e.peer_id()).unwrap();
    assert!(!info.status.can_call);
    assert_eq!(info.status.call_hint, "Too far for a call (more than 3 hops)");
    assert!(a.start_call(e.peer_id(), CallMode::FullDuplex).is_err());
    // Three hops still works.
    let d = &v[3].0;
    wait_until("D callable at 3 hops", Duration::from_secs(10), || {
        a.list_peers().iter().any(|p| p.peer_id == d.peer_id() && p.status.can_call)
    });
}

#[test]
fn a_group_call_reaches_a_member_through_a_relay() {
    // A — B — C: A hosts; C reaches A only through B (also a member).
    let v = chain(&["RgAlpha", "RgBravo", "RgCharlie"], "0.7.0");
    wait_both(&v[0].0, &v[2].0, 2);
    let gid = make_group(&v);
    let ((a, ra), (b, rb), (c, rc)) = (&v[0], &v[1], &v[2]);
    a.start_group_call(&gid, CallMode::FullDuplex).unwrap();
    accept_when_ringing(b, rb);
    accept_when_ringing(c, rc);
    wait_until("three in the call", Duration::from_secs(15), || {
        ra.participants.lock().unwrap().last().is_some_and(|p| p.len() == 3)
    });
    talk(&[(a, false), (b, false), (c, false)], 20);
    let heard = talk(&[(a, false), (b, false), (c, true)], 80);
    assert!(heard[0] > 0.0 && heard[1] > 0.0, "A and B hear C ({heard:?})");
    assert_eq!(c.call_stats().unwrap().transport, "Wi-Fi · 2 hops");
    a.end_call();
    wait_until("all end", Duration::from_secs(10), || rb.saw(CallState::Ended) && rc.saw(CallState::Ended));
}

#[test]
fn group_call_buttons_follow_members_coming_into_reach() {
    // The group is made while C is away; when C appears, the UI hears that the group can call.
    let (a, ra) = start_v7("ReachAlpha");
    let (c, rc) = start_v7("ReachCharlie");
    a.set_peer_trusted(c.peer_id(), true).unwrap();
    let gid = a.create_group("Reach", &[c.peer_id().to_string()]).unwrap().group_id;
    assert!(!a.list_groups()[0].can_call, "nobody in reach yet");
    c.register_external_peer("127.0.0.1", a.port()).unwrap();
    wait_until("A hears the group can call", Duration::from_secs(15), || {
        ra.group(&gid).is_some_and(|g| g.can_call && g.members.iter().any(|m| m.peer_id == c.peer_id() && m.is_reachable))
    });
    wait_until("C joins", Duration::from_secs(15), || member_count(&rc, &gid) == 2);
    wait_until("C hears the group can call", Duration::from_secs(15), || rc.group(&gid).is_some_and(|g| g.can_call));
    // C stops: A hears nobody can be called.
    c.stop();
    wait_until("A hears the group can't call", Duration::from_secs(15), || ra.group(&gid).is_some_and(|g| !g.can_call));
}

/// `secs` of a rising and falling tone at 16 kHz, as a microphone would give it.
fn speech(secs: f32) -> Vec<i16> {
    let n = (secs * 16_000.0) as usize;
    (0..n)
        .map(|i| {
            let t = i as f32 / 16_000.0;
            let level = 0.2 + 0.6 * (t * 1.3).sin().abs();
            (level * 12_000.0 * (t * 2.0 * std::f32::consts::PI * 220.0).sin()) as i16
        })
        .collect()
}

fn status_of(n: &Node, peer: &str, id: &str) -> Option<DeliveryStatus> {
    n.history(Some(peer), 50).into_iter().find(|m| m.message_id == id).map(|m| m.status)
}

fn avatar_seen(n: &Node, id: &str) -> u16 {
    peer_of(n, id).map(|p| p.avatar).unwrap_or(0)
}

#[test]
fn voice_messages_ping_info_avatar_and_delete_across_a_relay() {
    let v = chain(&["VoxAlpha", "VoxBravo", "VoxCharlie"], "0.8.0");
    let ((a, ra), (b, rb), (c, rc)) = (&v[0], &v[1], &v[2]);
    wait_both(a, c, 2);

    // A short one to the neighbour, a long one (several parts) through the relay.
    let short = a.send_voice_message(b.peer_id(), &speech(3.0)).unwrap();
    let long = a.send_voice_message(c.peer_id(), &speech(25.0)).unwrap();
    assert!(short.voice.as_ref().is_some_and(|v| v.waveform.len() == 40 && v.duration_ms == 3000));
    assert!(short.text.is_empty());
    wait_until("B gets the short clip", Duration::from_secs(15), || rb.got(&short.message_id));
    wait_until("C gets the long clip", Duration::from_secs(20), || rc.got(&long.message_id));
    wait_until("both Delivered", Duration::from_secs(15), || {
        status_of(a, c.peer_id(), &long.message_id) == Some(DeliveryStatus::Delivered)
            && status_of(a, b.peer_id(), &short.message_id) == Some(DeliveryStatus::Delivered)
    });
    let got = rc.messages.lock().unwrap().iter().find(|m| m.message_id == long.message_id).cloned().unwrap();
    assert_eq!((got.hops, got.voice.as_ref().map(|v| v.duration_ms)), (2, Some(25_000)));
    assert_eq!(c.history(Some(a.peer_id()), 5)[0].voice, got.voice, "stored with its waveform");
    let pcm = c.voice_clip(&long.message_id).unwrap();
    assert_eq!(pcm.len(), 25 * 16_000);
    assert!(pcm.iter().any(|&s| s.unsigned_abs() > 2_000), "sound, not silence");
    assert_eq!(a.voice_clip(&long.message_id).unwrap().len(), pcm.len(), "the sender keeps it too");
    assert!(ra.statuses.lock().unwrap().iter().all(|(_, s)| *s != DeliveryStatus::Failed));

    // Message info on both ends.
    let info = c.message_info(&long.message_id).unwrap();
    assert!(!info.is_outgoing && info.received_at.is_some() && info.hops == 2);
    assert_eq!(info.arrival.as_deref(), Some("Wi-Fi via VoxBravo"));
    assert_eq!((info.signal, info.from_mailbox), (None, false));
    let info = b.message_info(&short.message_id).unwrap();
    assert_eq!(info.arrival.as_deref(), Some("Wi-Fi, direct"));
    let info = a.message_info(&long.message_id).unwrap();
    assert!(info.is_outgoing && info.delivered_at.is_some() && info.attempts >= 1 && info.arrival.is_none());
    let text = a.send_direct_message(c.peer_id(), "and in words").unwrap();
    wait_until("C gets the text", Duration::from_secs(10), || rc.got(&text));
    assert_eq!(c.message_info(&text).unwrap().arrival.as_deref(), Some("Wi-Fi via VoxBravo"));

    // Ping, one hop and two.
    let p = a.ping_peer(c.peer_id()).unwrap();
    assert!(p.rtt_ms.is_some_and(|ms| ms > 0.0 && ms < 5_000.0), "{p:?}");
    assert_eq!((p.hops_there, p.hops_back, p.route.as_str()), (2, 2, "Wi-Fi via VoxBravo"));
    let p = b.ping_peer(a.peer_id()).unwrap();
    assert_eq!((p.hops_there, p.hops_back, p.route.as_str()), (1, 1, "Wi-Fi, direct"));
    assert_eq!(a.ping_peer(a.peer_id()), Err(TerraLinkError::PeerNotFound));

    // A profile icon reaches neighbours and, through them, the rest.
    let icon = 1 + 3 * 16 + 5;
    a.set_avatar(icon);
    assert_eq!(a.avatar(), icon);
    wait_until("B sees A's icon", Duration::from_secs(15), || avatar_seen(b, a.peer_id()) == icon);
    wait_until("C sees A's icon", Duration::from_secs(15), || avatar_seen(c, a.peer_id()) == icon);
    a.set_avatar(9_999);
    assert_eq!(a.avatar(), 0, "out of range is the default");

    // Deleting a message and a whole conversation.
    assert!(c.delete_message(&text));
    assert!(!c.delete_message(&text));
    assert!(c.message_info(&text).is_none());
    c.delete_conversation(a.peer_id());
    assert!(c.history(Some(a.peer_id()), 10).is_empty());
    assert!(c.voice_clip(&long.message_id).is_err(), "its clip goes too");
}

#[test]
fn cancelling_a_queued_message_stops_it_going_out() {
    let (a, _ra) = start_in("CancelAlpha", &std::env::temp_dir().join(format!("tl-test-ca-{}", uuid_like())).to_string_lossy(), 0, "0.8.0");
    let (b, rb) = start_in("CancelBravo", &std::env::temp_dir().join(format!("tl-test-cb-{}", uuid_like())).to_string_lossy(), 0, "0.8.0");
    let gone = a.send_direct_message(b.peer_id(), "never mind").unwrap();
    let kept = a.send_direct_message(b.peer_id(), "this one").unwrap();
    assert!(a.delete_message(&gone), "cancelled while pending");
    b.register_external_peer("127.0.0.1", a.port()).unwrap();
    wait_until("B gets the one kept", Duration::from_secs(15), || rb.got(&kept));
    thread::sleep(Duration::from_millis(500));
    assert!(!rb.got(&gone));
}

#[test]
fn group_voice_reaches_new_members_and_spares_older_ones() {
    // Old (0.7) — A — B: the old member gets the texts and keeps its link, but no voice.
    let v = chain(&["GvAlpha", "GvBravo"], "0.8.0");
    let (old, rold) = start_v7("GvOld7");
    let old = Arc::new(old);
    old.register_external_peer("127.0.0.1", v[0].0.port()).unwrap();
    wait_hops(&v[0].0, old.peer_id(), 1);
    wait_hops(&v[1].0, old.peer_id(), 2);
    let nodes = vec![v[0].clone(), v[1].clone(), (old.clone(), rold.clone())];
    let gid = make_group(&nodes);
    let ((a, ra), (_, rb)) = (&v[0], &v[1]);

    let clip = a.send_group_voice_message(&gid, &speech(20.0)).unwrap();
    assert_eq!(clip.group_id.as_deref(), Some(gid.as_str()));
    assert!(ra.got(&clip.message_id));
    wait_until("B gets the group clip", Duration::from_secs(20), || rb.got(&clip.message_id));
    let got = rb.messages.lock().unwrap().iter().find(|m| m.message_id == clip.message_id).cloned().unwrap();
    assert_eq!((got.group_id.as_deref(), got.voice.map(|v| v.duration_ms)), (Some(gid.as_str()), Some(20_000)));
    assert_eq!(v[1].0.voice_clip(&clip.message_id).unwrap().len(), 20 * 16_000);

    let text = a.send_group_message(&gid, "words still reach everyone").unwrap();
    wait_until("old member gets the text", Duration::from_secs(15), || rold.got(&text));
    // (A real 0.7 build can't decode a part and drops it: see the wire tests in mesh.rs.)
    assert_eq!(hops_to(&old, a.peer_id()), Some(1), "link stays up");

    // Direct voice, ping and the profile icon are for 0.8.0 and later.
    assert_eq!(a.send_voice_message(old.peer_id(), &speech(2.0)).map(|_| ()), Err(TerraLinkError::PeerNeedsUpdate));
    assert_eq!(a.ping_peer(old.peer_id()), Err(TerraLinkError::PeerNeedsUpdate));
    a.set_avatar(1 + 16 + 2);
    wait_until("B sees the icon", Duration::from_secs(15), || avatar_seen(&v[1].0, a.peer_id()) == 19);
    thread::sleep(Duration::from_secs(3));
    assert_eq!(avatar_seen(&old, a.peer_id()), 0, "not sent to 0.7");
    let dm = a.send_direct_message(old.peer_id(), "still here").unwrap();
    wait_until("old node gets a DM", Duration::from_secs(15), || rold.got(&dm));
}

#[test]
fn a_mailbox_hands_messages_to_a_peer_who_was_away() {
    let tmp = |n: &str| std::env::temp_dir().join(format!("tl-test-{n}-{}", uuid_like())).to_string_lossy().into_owned();
    let (adir, cdir) = (tmp("MailAlpha"), tmp("MailCharlie"));
    let (a, ra) = start_in("MailAlpha", &adir, 0, "0.8.0");
    let (b, _rb) = start_in("MailBravo", &tmp("MailBravo"), 0, "0.8.0");
    let (c, rc) = start_in("MailCharlie", &cdir, 0, "0.8.0");
    let (a, b) = (Arc::new(a), Arc::new(b));
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    c.register_external_peer("127.0.0.1", b.port()).unwrap();
    let (aid, cid) = (a.peer_id().to_string(), c.peer_id().to_string());
    wait_hops(&a, &cid, 2);
    // A and C have talked before, so A knows C's key.
    let hello = a.send_direct_message(&cid, "hello").unwrap();
    wait_until("C gets hello", Duration::from_secs(10), || rc.got(&hello));
    wait_until("hello Delivered", Duration::from_secs(10), || status_of(&a, &cid, &hello) == Some(DeliveryStatus::Delivered));

    // C goes away; A writes anyway and B holds it.
    c.stop();
    drop(c);
    drop(rc);
    wait_until("A loses C", Duration::from_secs(20), || hops_to(&a, &cid).is_none());
    a.set_mail_delay_secs(0);
    let text = a.send_direct_message(&cid, "for when you are back").unwrap();
    let voice = a.send_voice_message(&cid, &speech(20.0)).unwrap().message_id;
    wait_until("both held", Duration::from_secs(20), || {
        status_of(&a, &cid, &text) == Some(DeliveryStatus::Held) && status_of(&a, &cid, &voice) == Some(DeliveryStatus::Held)
    });
    assert!(ra.statuses.lock().unwrap().iter().any(|(m, s)| m == &text && *s == DeliveryStatus::Held));
    assert_eq!(a.message_info(&text).unwrap().mailbox_holders, 1);
    let u = b.mailbox_usage();
    assert!(u.enabled && u.messages >= 3 && u.recipients == 1 && u.bytes > 20_000, "{u:?}");

    // A leaves too. C comes back and gets both from B.
    a.stop();
    drop(a);
    let (c, rc) = start_in("MailCharlie", &cdir, 0, "0.8.0");
    c.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_until("C gets the text from the mailbox", Duration::from_secs(30), || rc.got(&text));
    wait_until("C gets the clip from the mailbox", Duration::from_secs(30), || rc.got(&voice));
    let m = rc.messages.lock().unwrap().iter().find(|m| m.message_id == text).cloned().unwrap();
    assert_eq!((m.sender_id.as_str(), m.text.as_str(), m.sender_name.as_str()), (aid.as_str(), "for when you are back", "MailAlpha"));
    assert!(c.message_info(&text).unwrap().from_mailbox);
    assert_eq!(c.voice_clip(&voice).unwrap().len(), 20 * 16_000);
    wait_until("B lets go once taken", Duration::from_secs(15), || b.mailbox_usage().messages == 0);

    // A returns and learns both were delivered.
    let (a, _ra) = start_in("MailAlpha", &adir, 0, "0.8.0");
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_until("A sees both Delivered", Duration::from_secs(30), || {
        status_of(&a, &cid, &text) == Some(DeliveryStatus::Delivered) && status_of(&a, &cid, &voice) == Some(DeliveryStatus::Delivered)
    });
    assert_eq!(rc.messages.lock().unwrap().iter().filter(|m| m.message_id == text).count(), 1, "once, not twice");

    // With the mailbox off, B holds nothing.
    b.set_mailbox_enabled(false);
    c.stop();
    drop(c);
    wait_until("A loses C again", Duration::from_secs(20), || hops_to(&a, &cid).is_none());
    a.set_mail_delay_secs(0);
    let later = a.send_direct_message(&cid, "nobody holds this").unwrap();
    thread::sleep(Duration::from_secs(5));
    assert_eq!(status_of(&a, &cid, &later), Some(DeliveryStatus::Pending));
    assert_eq!(b.mailbox_usage().messages, 0);
}

fn last_alert(r: &Recorder) -> Option<LoudAlert> {
    r.alerts.lock().unwrap().last().cloned()
}

fn sos_state(n: &Node, id: &str) -> Option<AlertState> {
    n.active_sos().and_then(|s: ActiveSos| s.people.into_iter().find(|p| p.peer_id == id)).map(|p| p.state)
}

#[test]
fn a_ring_needs_trust_on_both_sides_and_crosses_a_relay() {
    let v = chain(&["RingAlpha", "RingBravo", "RingCharlie"], "1.1.0");
    let ((a, ra), (b, _rb), (c, rc)) = (&v[0], &v[1], &v[2]);
    wait_both(a, c, 2);
    assert_eq!(a.ring_peer(c.peer_id()), Err(TerraLinkError::InvalidInput), "not someone A trusts");
    trust(a, &[b, c]);

    // C doesn't trust A: nothing happens there, and A isn't told why.
    a.ring_peer(c.peer_id()).unwrap();
    wait_until("no answer", Duration::from_secs(25), || a.ring_state(c.peer_id()) == Some(AlertState::NoAnswer));
    assert!(rc.alerts.lock().unwrap().is_empty());

    trust(c, &[a]);
    thread::sleep(Duration::from_secs(5));
    a.ring_peer(c.peer_id()).unwrap();
    wait_until("C rings", Duration::from_secs(25), || last_alert(rc).is_some_and(|x| x.active));
    let x = last_alert(rc).unwrap();
    assert_eq!((x.kind, x.loud, x.name.as_str(), x.peer_id.as_str()), (AlertKind::Ring, true, "RingAlpha", a.peer_id()));
    c.answer_alert(a.peer_id(), x.id, AlertState::Sounding);
    wait_until("A hears so", Duration::from_secs(10), || a.ring_state(c.peer_id()) == Some(AlertState::Sounding));
    a.stop_ring(c.peer_id());
    wait_until("it stops at C", Duration::from_secs(10), || last_alert(rc).is_some_and(|x| !x.active));
    assert_eq!(rc.alerts.lock().unwrap().iter().filter(|x| x.active).count(), 1, "rang once");
    assert!(c.active_alerts().is_empty());
    assert_eq!(ra.rings.lock().unwrap().last().map(|r| r.1), Some(AlertState::Stopped));
}

#[test]
fn an_sos_alerts_trusted_people_late_comers_and_survives_a_restart() {
    let dir = std::env::temp_dir().join(format!("tl-test-sos-{}", uuid_like())).to_string_lossy().to_string();
    let tmp = |n: &str| std::env::temp_dir().join(format!("tl-test-{n}-{}", uuid_like())).to_string_lossy().to_string();
    let (a, _) = start_in("SosAlpha", &dir, 0, "1.1.0");
    let (b, rb) = start_in("SosBravo", &tmp("sb"), 0, "1.1.0");
    let (old, rold) = start_in("SosOld", &tmp("so"), 0, "1.0.0");
    let (late, rlate) = start_in("SosLate", &tmp("sl"), 0, "1.1.0");
    let (stranger, rs) = start_in("SosStranger", &tmp("ss"), 0, "1.1.0");
    assert_eq!(a.send_sos(None), Err(TerraLinkError::NoTrustedPeers));
    for n in [&b, &old, &late] {
        a.set_peer_trusted(n.peer_id(), true).unwrap();
        n.set_peer_trusted(a.peer_id(), true).unwrap();
    }
    b.set_loud_alerts(false);
    for n in [&b, &old, &stranger] {
        n.register_external_peer("127.0.0.1", a.port()).unwrap();
        wait_both(&a, n, 1);
    }

    a.send_sos(None).unwrap();
    wait_until("B is alerted", Duration::from_secs(15), || last_alert(&rb).is_some());
    let x = last_alert(&rb).unwrap();
    assert_eq!((x.kind, x.active, x.loud, x.location), (AlertKind::Sos, true, false, None), "loud alerts are off there");
    let texts = |r: &Recorder| r.messages.lock().unwrap().iter().map(|m| m.text.clone()).collect::<Vec<_>>();
    wait_until("both get the message", Duration::from_secs(15), || {
        texts(&rb).contains(&"SOS, I need help".into()) && texts(&rold).contains(&"SOS, I need help".into())
    });
    wait_until("the old one is marked", Duration::from_secs(10), || sos_state(&a, old.peer_id()) == Some(AlertState::MessageOnly));
    assert!(rold.alerts.lock().unwrap().is_empty());

    // The location turns up later, and B answers.
    let here = SharedLocation { latitude: 3.07, longitude: 101.5, accuracy_m: Some(12) };
    a.set_sos_location(here);
    wait_until("B sees where", Duration::from_secs(15), || last_alert(&rb).is_some_and(|x| x.location == Some(here)));
    b.answer_alert(a.peer_id(), x.id, AlertState::OnMyWay);
    wait_until("A hears B is coming", Duration::from_secs(10), || sos_state(&a, b.peer_id()) == Some(AlertState::OnMyWay));
    assert_eq!(sos_state(&a, late.peer_id()), Some(AlertState::Waiting));

    // A restarts; then the last one comes into range.
    a.stop();
    drop(a);
    let (a, ra) = start_in("SosAlpha", &dir, 0, "1.1.0");
    assert_eq!(a.active_sos().map(|s| s.location), Some(Some(here)));
    late.register_external_peer("127.0.0.1", a.port()).unwrap();
    wait_until("the late one is alerted", Duration::from_secs(25), || last_alert(&rlate).is_some_and(|x| x.location == Some(here)));
    let y = last_alert(&rlate).unwrap();
    assert_eq!(y.id, x.id, "the same SOS");

    a.end_sos();
    assert!(a.active_sos().is_none());
    wait_until("it ends there", Duration::from_secs(15), || last_alert(&rlate).is_some_and(|x| !x.active));
    wait_until("and says so", Duration::from_secs(15), || texts(&rlate).contains(&"I'm safe now".into()));
    assert!(rs.alerts.lock().unwrap().is_empty() && texts(&rs).is_empty(), "strangers see nothing");
    assert!(!texts(&ra).is_empty());
    a.stop();
    let (a, _) = start_in("SosAlpha", &dir, 0, "1.1.0");
    assert!(a.active_sos().is_none());
}

/// Five devices that all reach each other over Bluetooth links, on the current version.
fn bluetooth_room() -> (Arc<Radio>, Vec<(Arc<Node>, Arc<Recorder>)>) {
    let radio = Radio::new();
    let room: Vec<(Arc<Node>, Arc<Recorder>)> = (0..5)
        .map(|i| {
            let name = format!("RoomBt{i}");
            let (n, r) = start_in(&name, &temp_dir(&name), 0, "1.2.0");
            (radio.add(n), r)
        })
        .collect();
    for i in 0..5 {
        for j in i + 1..5 {
            radio.connect(i, j, (i * 10 + j) as u32);
        }
    }
    wait_until("everyone connected", Duration::from_secs(15), || {
        room.iter().all(|(n, _)| n.list_peers().iter().filter(|p| p.hop_count == 1).count() == 4)
    });
    thread::sleep(Duration::from_secs(5)); // everyone has everyone's list
    (radio, room)
}

#[test]
fn a_broadcast_gets_around_a_dead_link() {
    let (radio, room) = bluetooth_room();
    // Every device but the sender loses its link from the sender in turn; nobody knows yet.
    for to in 1..5 {
        *radio.dead.lock().unwrap() = [to as u32].into();
        let id = room[0].0.send_broadcast_message(&format!("Around {to}")).unwrap();
        wait_until("it arrives through another device", Duration::from_secs(3), || room[1..].iter().all(|(_, r)| r.got(&id)));
    }
}

#[test]
fn a_missed_routing_update_is_asked_for_again() {
    let (radio, room) = bluetooth_room();
    let (late, _) = start_in("RoomLate", &temp_dir("RoomLate"), 0, "1.2.0");
    // Device 0 tells everyone about the late one while its links lose everything.
    *radio.dead.lock().unwrap() = [1, 2, 3, 4].into();
    late.register_external_peer("127.0.0.1", room[0].0.port()).unwrap();
    wait_hops(&room[0].0, late.peer_id(), 1);
    thread::sleep(Duration::from_millis(2500));
    assert!(room[1..].iter().all(|(n, _)| hops_to(n, late.peer_id()).is_none()));
    radio.dead.lock().unwrap().clear();
    let t = Instant::now();
    for (n, _) in &room[1..] {
        wait_hops(n, late.peer_id(), 2);
    }
    assert!(t.elapsed() < Duration::from_secs(6), "at the next beat, not with the next whole list");
}

#[test]
fn two_gateways_share_one_lora_mesh() {
    let mesh = FakeMesh::new(0);
    let names = ["GateSender", "GateOne", "GateTwo", "GateFar"];
    let v: Vec<(Arc<Node>, Arc<Recorder>)> = names
        .iter()
        .map(|n| {
            let (node, rec) = start_in(n, &temp_dir(n), 0, "1.2.0");
            (Arc::new(node), rec)
        })
        .collect();
    // The sender, One and Two on one Wi-Fi; One, Two and Far have radios on one mesh.
    for (i, j) in [(0, 1), (0, 2), (1, 2)] {
        v[j].0.register_external_peer("127.0.0.1", v[i].0.port()).unwrap();
    }
    for (n, _) in &v[1..] {
        mesh.attach(n, 1);
    }
    let far = v[3].0.peer_id();
    wait_until("both gateways hear the far one", Duration::from_secs(20), || {
        v[1..3].iter().all(|(n, _)| peer_kind(n, far) == Some((1, LinkKind::Lora)))
    });
    thread::sleep(Duration::from_secs(9)); // hellos and announces are through
    let sent = || [1, 2].map(|i| v[i].0.lora_floods());
    // Only one of them puts it on the air, whoever's turn it is.
    let mut first = [0, 0];
    for m in 0..3 {
        let before = sent();
        let id = v[0].0.send_broadcast_message(&format!("Over the hill {m}")).unwrap();
        wait_until("the far one has it", Duration::from_secs(4), || v[3].1.got(&id));
        thread::sleep(Duration::from_secs(6)); // past the second one's turn
        let after = sent();
        assert_eq!(after[0] + after[1], before[0] + before[1] + 1, "one gateway, not both: {before:?} to {after:?}");
        first[usize::from(after[1] > before[1])] += 1;
    }
    println!("turns taken: {first:?}");
    // Either radio can stop working: the other one steps in.
    for broken in 0..2 {
        *mesh.broken.lock().unwrap() = [broken].into();
        let id = v[0].0.send_broadcast_message(&format!("Anyone there {broken}")).unwrap();
        wait_until("it arrives anyway", Duration::from_secs(10), || v[3].1.got(&id));
    }
}

// ---------------------------------------------------------------------------
// Receipts for group messages (1.3.0)
// ---------------------------------------------------------------------------

/// (members, delivered, read) of an own group message, as its chat shows it.
fn receipts_of(n: &Node, gid: &str, id: &str) -> Option<(u32, u32, u32)> {
    n.group_history(gid, None, 50).into_iter().find(|m| m.message_id == id)?.receipts.map(|r| (r.members, r.delivered, r.read))
}

fn new_node(name: &str, app: &str) -> (Arc<Node>, Arc<Recorder>) {
    let (n, r) = start_in(name, &temp_dir(name), 0, app);
    (Arc::new(n), r)
}

#[test]
fn group_messages_show_who_has_and_who_read_them() {
    // A — B — C on 1.3.0, and an older D beside A.
    let mut v = chain(&["RcptAlpha", "RcptBravo", "RcptCharlie"], "1.3.0");
    let old = new_node("RcptDelta", "1.2.1");
    old.0.register_external_peer("127.0.0.1", v[0].0.port()).unwrap();
    wait_hops(&v[0].0, old.0.peer_id(), 1);
    wait_hops(&v[0].0, v[2].0.peer_id(), 2);
    v.push(old);
    let gid = make_group(&v);
    let ((a, ra), (b, rb), (c, rc), (d, rd)) = (&v[0], &v[1], &v[2], &v[3]);

    // An older sender gets no receipts.
    let from_old = d.send_group_message(&gid, "from an older version").unwrap();
    wait_until("all have it", Duration::from_secs(15), || [ra, rb, rc].iter().all(|r| r.got(&from_old)));
    thread::sleep(Duration::from_secs(6));
    assert!(rd.receipts.lock().unwrap().is_empty());
    // (This D would confirm, having the new code; a real one can't.)
    d.stop();
    wait_until("A loses D", Duration::from_secs(20), || hops_to(a, d.peer_id()).is_none());

    let id = a.send_group_message(&gid, "who has this?").unwrap();
    assert_eq!(receipts_of(a, &gid, &id), Some((3, 0, 0)), "nobody yet");
    let shown = ra.messages.lock().unwrap().iter().find(|m| m.message_id == id).cloned().unwrap();
    assert_eq!(shown.receipts, Some(GroupReceipts { members: 3, delivered: 0, read: 0 }));
    wait_until("B and C confirm", Duration::from_secs(20), || receipts_of(a, &gid, &id) == Some((3, 2, 0)));

    // Info names everyone.
    let info = a.message_info(&id).unwrap();
    let member = |i: &terralink_core::MessageInfo, n: &Node| i.members.iter().find(|m| m.peer_id == n.peer_id()).cloned().unwrap();
    assert_eq!(info.members.len(), 3);
    let (mb, md) = (member(&info, b), member(&info, d));
    assert!(mb.delivered_at.is_some() && mb.read_at.is_none() && !mb.needs_update);
    assert_eq!(mb.display_name, "RcptBravo");
    assert!(md.delivered_at.is_none() && md.needs_update);

    // C reads it. B does too, but doesn't tell.
    b.set_read_receipts(false);
    b.mark_group_read(&gid);
    c.mark_group_read(&gid);
    wait_until("C read it", Duration::from_secs(20), || receipts_of(a, &gid, &id) == Some((3, 2, 1)));
    thread::sleep(Duration::from_secs(6));
    assert_eq!(receipts_of(a, &gid, &id), Some((3, 2, 1)));
    let info = a.message_info(&id).unwrap();
    assert_eq!(info.members[0].peer_id, c.peer_id(), "those who read it come first");
    // The app heard of each step once, the last one being what the chat shows.
    let told: Vec<(u32, u32)> =
        ra.receipts.lock().unwrap().iter().filter(|(m, _)| *m == id).map(|(_, r)| (r.delivered, r.read)).collect();
    assert_eq!(told, [(1, 0), (2, 0), (2, 1)]);

    // Only the sender learns any of it, and only for own messages.
    for (n, r) in [(b, rb), (c, rc)] {
        assert_eq!(receipts_of(n, &gid, &id), None);
        assert!(r.receipts.lock().unwrap().is_empty());
        assert!(n.message_info(&id).unwrap().members.is_empty());
    }

    // A voice message counts the same way.
    let clip = c.send_group_voice_message(&gid, &speech(3.0)).unwrap().message_id;
    assert_eq!(receipts_of(c, &gid, &clip), Some((3, 0, 0)));
    wait_until("A and B have the clip", Duration::from_secs(20), || receipts_of(c, &gid, &clip) == Some((3, 2, 0)));
}

#[test]
fn a_member_who_was_away_confirms_later() {
    let (adir, cdir) = (temp_dir("AwayAlpha"), temp_dir("AwayCharlie"));
    let at = |name: &str, dir: &str| {
        let (n, r) = start_in(name, dir, 0, "1.3.0");
        (Arc::new(n), r)
    };
    let (a, b, c) = (at("AwayAlpha", &adir), new_node("AwayBravo", "1.3.0"), at("AwayCharlie", &cdir));
    for n in [&a, &c] {
        n.0.register_external_peer("127.0.0.1", b.0.port()).unwrap();
    }
    wait_hops(&a.0, c.0.peer_id(), 2);
    let gid = make_group(&[a.clone(), b.clone(), c.clone()]);

    // C is off when A writes, and gets the message from B, who carried it.
    c.0.stop();
    wait_until("A loses C", Duration::from_secs(20), || hops_to(&a.0, c.0.peer_id()).is_none());
    let id = a.0.send_group_message(&gid, "see you at the bridge").unwrap();
    wait_until("B confirms", Duration::from_secs(20), || receipts_of(&a.0, &gid, &id) == Some((2, 1, 0)));
    let (c, rc) = at("AwayCharlie", &cdir);
    c.register_external_peer("127.0.0.1", b.0.port()).unwrap();
    wait_until("C gets it", Duration::from_secs(30), || rc.got(&id));
    wait_until("C confirms", Duration::from_secs(30), || receipts_of(&a.0, &gid, &id) == Some((2, 2, 0)));

    // A goes off right after writing: the receipts wait for it, on disk too.
    let id = a.0.send_group_message(&gid, "battery is low").unwrap();
    wait_until("both have it", Duration::from_secs(10), || rc.got(&id) && b.1.got(&id));
    a.0.stop();
    c.mark_group_read(&gid);
    let cport = c.port();
    c.stop();
    thread::sleep(Duration::from_secs(2));
    let (c, _rc) = {
        let (n, r) = start_in("AwayCharlie", &cdir, cport, "1.3.0");
        (Arc::new(n), r)
    };
    c.register_external_peer("127.0.0.1", b.0.port()).unwrap();
    let (a, _) = at("AwayAlpha", &adir);
    a.register_external_peer("127.0.0.1", b.0.port()).unwrap();
    wait_until("B has it and C read it", Duration::from_secs(40), || receipts_of(&a, &gid, &id) == Some((2, 2, 1)));
}

#[test]
fn group_receipts_stay_off_lora() {
    let mesh = FakeMesh::new(0);
    let (x, rx) = new_node("RcptLoraX", "1.3.0");
    let (y, ry) = new_node("RcptLoraY", "1.3.0");
    mesh.attach(&x, 1);
    mesh.attach(&y, 1);
    wait_until("X and Y meet on LoRa", Duration::from_secs(20), || {
        peer_kind(&x, y.peer_id()) == Some((1, LinkKind::Lora)) && peer_kind(&y, x.peer_id()) == Some((1, LinkKind::Lora))
    });
    trust(&x, &[&y]);
    let gid = x.create_group("Far", &[y.peer_id().to_string()]).unwrap().group_id;
    wait_until("Y joins", Duration::from_secs(40), || member_count(&ry, &gid) == 2);
    let id = x.send_group_message(&gid, "over the hill").unwrap();
    wait_until("Y has it", Duration::from_secs(40), || ry.got(&id));
    y.mark_group_read(&gid);
    thread::sleep(Duration::from_secs(8));
    assert_eq!(receipts_of(&x, &gid, &id), Some((1, 0, 0)));
    assert!(rx.receipts.lock().unwrap().is_empty());
    // They meet on Wi-Fi: now it can be said.
    y.register_external_peer("127.0.0.1", x.port()).unwrap();
    wait_until("X hears that Y read it", Duration::from_secs(30), || receipts_of(&x, &gid, &id) == Some((1, 1, 1)));
}
