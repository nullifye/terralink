//! What a device passes on when a neighbour sends it something the app never would. The test
//! plays the neighbours itself, speaking the wire format over Bluetooth links.

use serde::{Deserialize, Serialize};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use terralink_core::{
    AlertState, CallMode, CallState, ChatMessage, DeliveryStatus, GroupInfo, GroupReceipts, LinkDelegate, LoudAlert, Node, NodeConfig, NodeEventHandler,
    PeerInfo,
};

// The parts of the wire format used here, as the core writes them.
#[derive(Serialize, Deserialize, Default)]
struct Meta(String, String, String, String);

#[derive(Serialize, Deserialize)]
struct Status(u8, bool, u32, String, u16, u16, u8, u8);

impl Default for Status {
    fn default() -> Self {
        Status(255, false, 2, String::new(), 0, 0, 0, 255)
    }
}

#[derive(Serialize, Deserialize)]
struct Hello(String, String, u16, Meta, Status);

#[derive(Serialize, Deserialize)]
struct Peer(String, String, u8, Meta, Status);

#[derive(Serialize, Deserialize)]
enum Body {
    Handshake {
        stage: u8,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    Announce {
        peers: Vec<Peer>,
        status: Option<Status>,
    },
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    id: Vec<u8>,
    src: String,
    dst: Option<String>,
    ttl: u8,
    hops: u8,
    body: Body,
}

#[derive(Serialize, Deserialize)]
enum Wire {
    Hello(Hello),
    Env(Envelope),
}

fn frame(w: &Wire) -> Vec<u8> {
    let body = rmp_serde::to_vec(w).unwrap();
    let mut v = (body.len() as u32).to_be_bytes().to_vec();
    v.extend(body);
    v
}

struct Quiet;

impl NodeEventHandler for Quiet {
    fn on_peer_upserted(&self, _peer: PeerInfo) {}
    fn on_peer_lost(&self, _peer_id: String) {}
    fn on_message_received(&self, _message: ChatMessage) {}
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

/// Keeps every frame the device sends.
#[derive(Default)]
struct Links(Mutex<Vec<(u32, Vec<u8>)>>);

impl LinkDelegate for Links {
    fn send_frame(&self, link_id: u32, data: Vec<u8>) -> bool {
        self.0.lock().unwrap().push((link_id, data));
        true
    }
    fn send_voice(&self, _link_id: u32, _data: Vec<u8>) -> bool {
        true
    }
    fn link_realtime(&self, _link_id: u32, _realtime: bool) {}
    fn close_link(&self, _link_id: u32) {}
}

impl Links {
    /// (link, envelope) of what was sent for someone else.
    fn passed_on(&self, own: &str) -> Vec<(u32, Envelope)> {
        let sent = self.0.lock().unwrap();
        sent.iter()
            .filter_map(|(l, f)| match rmp_serde::from_slice(&f[4..]) {
                Ok(Wire::Env(e)) if e.src != own => Some((*l, e)),
                _ => None,
            })
            .collect()
    }
}

#[test]
fn a_neighbours_claims_have_limits() {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("tl-wire-{}-{nanos:x}", std::process::id()));
    let node = Node::start(
        NodeConfig {
            display_name: "Middle".into(),
            storage_dir: dir.to_string_lossy().into(),
            listen_port: 0,
            beacon_interval_secs: 2,
            enable_discovery: false,
            device_brand: String::new(),
            device_model: String::new(),
            os_version: String::new(),
            app_version: "1.2.0".into(),
        },
        Arc::new(Quiet),
    )
    .unwrap();
    let links = Arc::new(Links::default());
    node.set_link_delegate(links.clone());
    let id = |c: char| c.to_string().repeat(32);
    let (left, right) = (id('1'), id('2'));
    for (link, peer) in [(1, &left), (2, &right)] {
        node.link_opened(link, false);
        let meta = Meta(String::new(), String::new(), String::new(), "1.1.0".into());
        node.link_data(link, frame(&Wire::Hello(Hello(peer.clone(), "Neighbour".into(), 0, meta, Status::default()))));
    }
    let wait = |what: &str, f: &dyn Fn() -> bool| {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(5), "timed out: {what}");
            thread::sleep(Duration::from_millis(20));
        }
    };
    wait("both neighbours known", &|| node.list_peers().len() == 2);
    let send = |n: u8, src: &str, dst: Option<String>, ttl: u8, body: Body| {
        node.link_data(1, frame(&Wire::Env(Envelope { id: vec![n; 16], src: src.into(), dst, ttl, hops: 0, body })));
    };
    let hears_of = |c: char| node.list_peers().iter().any(|p| p.peer_id == id(c));
    let list = |c: char| Body::Announce { peers: vec![Peer(id(c), "Someone".into(), 1, Meta::default(), Status::default())], status: None };

    // A list is taken from the neighbour on that link only, and never passed on.
    send(1, &right, None, 5, list('7'));
    send(2, &left, Some(id('9')), 5, list('8'));
    send(3, &left, None, 5, list('6'));
    wait("the neighbour's own list counts", &|| hears_of('6'));
    assert!(!hears_of('7') && !hears_of('8'));

    // A message claiming 255 hops goes on with what is left of 5; the same one again doesn't.
    for _ in 0..2 {
        send(4, &id('5'), Some(id('9')), 255, Body::Handshake { stage: 1, data: vec![0; 32] });
    }
    wait("the message goes on", &|| !links.passed_on(node.peer_id()).is_empty());
    thread::sleep(Duration::from_millis(300));
    let on = links.passed_on(node.peer_id());
    assert_eq!(on.len(), 1);
    assert_eq!((on[0].0, on[0].1.ttl, on[0].1.hops), (2, 4, 1));
    assert!(matches!(on[0].1.body, Body::Handshake { .. }));
    node.stop();
}
