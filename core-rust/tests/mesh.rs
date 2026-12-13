//! Three in-process nodes on loopback with discovery disabled and an explicit
//! A — B — C chain (A and C cannot reach each other directly).

use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use terralink_core::{
    meshtastic::{encode_from_radio as fake_radio, BROADCAST},
    CallMode, CallOutcome, CallState, ChatMessage, DeliveryStatus, LinkDelegate, LinkKind, Node, NodeConfig,
    NodeEventHandler, PeerInfo, RadioDelegate, SoundMode, TerraLinkError, FRAME_SAMPLES,
};

#[derive(Default)]
struct Recorder {
    peers: Mutex<Vec<PeerInfo>>,
    messages: Mutex<Vec<ChatMessage>>,
    statuses: Mutex<Vec<(String, DeliveryStatus)>>,
    calls: Mutex<Vec<(String, CallState)>>,
    ptt: Mutex<Vec<bool>>,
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
    fn on_call_state_changed(&self, peer: String, state: CallState, _mode: CallMode) {
        self.calls.lock().unwrap().push((peer, state));
    }
    fn on_remote_ptt(&self, _peer: String, talking: bool) {
        self.ptt.lock().unwrap().push(talking);
    }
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
        if self.radio.muted.load(std::sync::atomic::Ordering::Relaxed) {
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

    // IP reaches B: the Bluetooth link closes and B stays reachable over IP.
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_until("Bluetooth link closed", Duration::from_secs(10), || radio.open_links() == 0);
    wait_until("A reaches B over IP", Duration::from_secs(10), || {
        peer_kind(&a, b.peer_id()) == Some((1, LinkKind::Ip))
    });
    assert!(!a.link_wanted(&b.peer_id()[..8]), "IP works");
}

/// A tone frame, and the energy of what one node plays back.
fn tone() -> [i16; FRAME_SAMPLES] {
    let mut t = [0i16; FRAME_SAMPLES];
    for (i, s) in t.iter_mut().enumerate() {
        *s = ((i as f32 * 0.17).sin() * 9000.0) as i16;
    }
    t
}

/// Feeds `frames` of tone into the nodes that talk, 20 ms apart, and returns the playback
/// energy each node heard.
fn talk(nodes: &[(&Arc<Node>, bool)], frames: usize) -> Vec<f64> {
    let t = tone();
    let mut out = [0i16; FRAME_SAMPLES];
    let mut energy = vec![0f64; nodes.len()];
    for _ in 0..frames {
        for (n, speaks) in nodes {
            if *speaks {
                n.audio().write_capture(&t);
            }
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

    // Wi-Fi arrives mid-call: the Bluetooth link closes and voice carries on over UDP.
    a.register_external_peer("127.0.0.1", b.port()).unwrap();
    wait_until("Bluetooth link closed", Duration::from_secs(10), || radio.open_links() == 0);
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
    assert_eq!(b.unread_counts(), vec![terralink_core::UnreadCount { peer_id: Some(a.peer_id().into()), count: 1 }]);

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
