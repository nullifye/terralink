//! Three in-process nodes on loopback with discovery disabled and an explicit
//! A — B — C chain (A and C cannot reach each other directly).

use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use terralink_core::{
    CallMode, CallOutcome, CallState, ChatMessage, DeliveryStatus, Node, NodeConfig, NodeEventHandler, PeerInfo,
    FRAME_SAMPLES,
};

#[derive(Default)]
struct Recorder {
    peers: Mutex<Vec<PeerInfo>>,
    messages: Mutex<Vec<ChatMessage>>,
    statuses: Mutex<Vec<(String, DeliveryStatus)>>,
    calls: Mutex<Vec<(String, CallState)>>,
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
    fn on_remote_ptt(&self, _peer: String, _talking: bool) {}
}

fn start(name: &str) -> (Node, Arc<Recorder>) {
    let dir = std::env::temp_dir().join(format!("tl-test-{}-{}", name, uuid_like()));
    let rec = Arc::new(Recorder::default());
    let node = Node::start(
        NodeConfig {
            display_name: name.into(),
            storage_dir: dir.to_string_lossy().into_owned(),
            listen_port: 0,
            beacon_interval_secs: 2,
            enable_discovery: false,
        },
        rec.clone(),
    )
    .expect("node start");
    (node, rec)
}

fn uuid_like() -> String {
    format!("{:x}", Instant::now().elapsed().as_nanos() ^ std::process::id() as u128 ^ rand_seed())
}

fn rand_seed() -> u128 {
    let x = Box::new(0u8);
    &*x as *const u8 as u128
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
