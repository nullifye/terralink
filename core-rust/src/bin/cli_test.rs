//! TerraLink CLI verification harness (PRD roadmap step 2).
//!
//!   cargo run --release --bin cli_test -- --name Alpha --port 45001
//!   cargo run --release --bin cli_test -- --name Bravo --port 45002
//!
//! Extra: `--peer ip:port` (repeatable) adds a manual link, `--no-discovery`
//! disables multicast (build explicit A–B–C chains to see multi-hop routing),
//! `--dir PATH` overrides the storage directory, `--tone HZ` sets the test tone.

use std::{
    env,
    f32::consts::PI,
    io::{self, BufRead, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use terralink_core::{
    CallMode, CallState, ChatMessage, DeliveryStatus, GroupInfo, GroupReceipts, Node, NodeConfig, NodeEventHandler, PeerInfo, SoundMode,
    FRAME_SAMPLES, SAMPLE_RATE,
};

fn prompt() {
    print!("> ");
    let _ = io::stdout().flush();
}

fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

struct CliHandler {
    in_call: Arc<AtomicBool>,
}

impl NodeEventHandler for CliHandler {
    fn on_peer_upserted(&self, p: PeerInfo) {
        let route = if p.hop_count <= 1 {
            format!("direct {}:{}", p.ip_address, p.port)
        } else {
            format!("{} hops", p.hop_count)
        };
        let battery = if p.battery_percent <= 100 {
            format!(" 🔋{}%{}", p.battery_percent, if p.battery_charging { "⚡" } else { "" })
        } else {
            String::new()
        };
        let dist = if p.estimated_meters >= 0.0 {
            format!(" ~{:.0} m ({} dBm)", p.estimated_meters, p.rssi_dbm)
        } else {
            String::new()
        };
        println!(
            "\n[+] PEER {} ({}) {} · {} {}{}{}",
            p.display_name,
            short(&p.peer_id),
            route,
            p.device_brand,
            p.os_version,
            battery,
            dist
        );
        prompt();
    }
    fn on_peer_lost(&self, id: String) {
        println!("\n[-] PEER LOST {}", short(&id));
        prompt();
    }
    fn on_message_received(&self, m: ChatMessage) {
        let ch = match (m.recipient_id.is_none(), m.is_request) {
            (true, _) => "EMERGENCY",
            (false, true) => "DM REQUEST",
            (false, false) => "DM",
        };
        let who = if m.is_outgoing { "you".to_string() } else { m.sender_name.clone() };
        println!("\n[{ch} | hops:{} | {:?}] {who}: {}  (id {})", m.hops, m.status, m.text, short(&m.message_id));
        prompt();
    }
    fn on_message_status(&self, id: String, status: DeliveryStatus) {
        let mark = match status {
            DeliveryStatus::Pending => "…",
            DeliveryStatus::Sent => "✓",
            DeliveryStatus::Delivered => "✓✓",
            DeliveryStatus::Failed => "✗",
            DeliveryStatus::Read => "✓✓ read",
            DeliveryStatus::Held => "✉ held",
        };
        println!("\n[status] {} {mark} {:?}", short(&id), status);
        prompt();
    }
    fn on_group_receipts(&self, id: String, r: GroupReceipts) {
        println!("\n[group] {}: {} of {} have it, {} read it", short(&id), r.delivered, r.members, r.read);
        prompt();
    }
    fn on_call_participants(&self, participants: Vec<String>) {
        let names: Vec<&str> = participants.iter().map(|p| short(p)).collect();
        println!("\n[CALL] in the call: {}", names.join(", "));
        prompt();
    }
    fn on_group_updated(&self, group: GroupInfo) {
        println!("\n[group] {} ({}) · {} members", group.name, short(&group.group_id), group.members.len());
        prompt();
    }
    fn on_group_removed(&self, group_id: String) {
        println!("\n[group] left {}", short(&group_id));
        prompt();
    }
    fn on_alert(&self, a: terralink_core::LoudAlert) {
        println!("\n[alert] {:?} from {}: {}", a.kind, a.name, if a.active { "on" } else { "over" });
        prompt();
    }
    fn on_ring_state(&self, peer_id: String, state: terralink_core::AlertState) {
        println!("\n[ring] {}: {}", short(&peer_id), terralink_core::alert_state_label(terralink_core::AlertKind::Ring, state));
        prompt();
    }
    fn on_sos_changed(&self) {}
    fn on_call_state_changed(&self, peer: String, state: CallState, mode: CallMode, group_id: Option<String>) {
        let group = group_id.map(|g| format!(" group {}", short(&g))).unwrap_or_default();
        println!("\n[CALL] {} -> {:?} ({:?}){group}", short(&peer), state, mode);
        match state {
            CallState::Connected => self.in_call.store(true, Ordering::SeqCst),
            CallState::Ended | CallState::Rejected => self.in_call.store(false, Ordering::SeqCst),
            CallState::RingingIncoming => println!("    type /accept or /reject"),
            CallState::RingingOutgoing | CallState::RingingRemote => {}
        }
        prompt();
    }
    fn on_remote_ptt(&self, peer: String, talking: bool) {
        println!("\n[PTT] {} {}", short(&peer), if talking { "is talking" } else { "released" });
        prompt();
    }
}

/// Nearby peers first, then known (including blocked/offline) peers.
fn resolve_peer(node: &Node, needle: &str) -> Option<String> {
    if needle.is_empty() {
        return None;
    }
    let mut cands: Vec<(String, String)> =
        node.list_peers().into_iter().map(|p| (p.peer_id, p.display_name)).collect();
    cands.extend(node.known_peers().into_iter().map(|k| (k.peer_id, k.display_name)));
    cands
        .iter()
        .find(|(id, _)| id == needle)
        .or_else(|| cands.iter().find(|(id, _)| id.starts_with(needle)))
        .or_else(|| cands.iter().find(|(_, name)| name.eq_ignore_ascii_case(needle)))
        .map(|(id, _)| id.clone())
}

fn main() {
    let mut args = env::args().skip(1);
    let mut name = None;
    let mut port: u16 = 45001;
    let mut peers = Vec::new();
    let mut discovery = true;
    let mut dir = None;
    let mut tone: f32 = 440.0;
    let mut positional = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--name" => name = args.next(),
            "--port" => port = args.next().and_then(|p| p.parse().ok()).expect("--port <u16>"),
            "--peer" => peers.push(args.next().expect("--peer ip:port")),
            "--no-discovery" => discovery = false,
            "--dir" => dir = args.next(),
            "--tone" => tone = args.next().and_then(|t| t.parse().ok()).expect("--tone <hz>"),
            "-h" | "--help" => {
                println!("usage: cli_test --name NAME [--port 45001] [--peer ip:port]... [--no-discovery] [--dir PATH] [--tone HZ]");
                return;
            }
            other => positional.push(other.to_string()),
        }
    }
    // legacy form: cli_test NAME PORT
    if name.is_none() && !positional.is_empty() {
        name = Some(positional[0].clone());
        if let Some(p) = positional.get(1).and_then(|p| p.parse().ok()) {
            port = p;
        }
    }
    let name = name.unwrap_or_else(|| "CLI-Node".into());
    let dir = dir.unwrap_or_else(|| {
        env::temp_dir()
            .join(format!("terralink_cli_{}", name.to_lowercase()))
            .to_string_lossy()
            .into_owned()
    });

    let in_call = Arc::new(AtomicBool::new(false));
    let node = Node::start(
        NodeConfig {
            display_name: name.clone(),
            storage_dir: dir.clone(),
            listen_port: port,
            beacon_interval_secs: 2,
            enable_discovery: discovery,
            device_brand: "TerraLink".into(),
            device_model: "cli_test".into(),
            os_version: std::env::consts::OS.into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
        },
        Arc::new(CliHandler { in_call: in_call.clone() }),
    )
    .expect("failed to start TerraLink node");
    let id = node.identity();
    println!(
        "=== TerraLink node '{}' id {} listening on :{} (storage {}) ===",
        id.display_name, id.peer_id, id.listen_port, dir
    );
    for p in &peers {
        if let Some((ip, port)) = p.rsplit_once(':') {
            match port.parse() {
                Ok(port) => {
                    if let Err(e) = node.register_external_peer(ip, port) {
                        println!("bad --peer {p}: {e}");
                    }
                }
                Err(_) => println!("bad --peer {p}"),
            }
        }
    }
    println!(
        "commands: /peers  /all MSG  /loc LAT LON [MSG]  /dm PEER MSG  /history [PEER]  /call PEER [ptt]  /accept  /reject\n          /hangup  /ptt on|off  /mute on|off  /stats  /connect IP:PORT  /eco  /emergency\n          /battery N [charging]  /sound on|vibrate|silent|dnd [VOL]  /net MODE  /details PEER  /verify PEER\n          /known  /block PEER  /unblock PEER  /trust PEER  /untrust PEER  /trustedonly on|off  /flood PEER N  /quit\n(PEER = full id, id prefix or display name)"
    );

    // Simulated audio device: 20 ms tone in, measure what comes out.
    let audio = node.audio();
    let flag = in_call.clone();
    thread::spawn(move || {
        let mut phase = 0f32;
        let mut pcm = [0i16; FRAME_SAMPLES];
        let mut out = [0i16; FRAME_SAMPLES];
        let mut last_report = Instant::now();
        let (mut energy, mut samples) = (0f64, 0u64);
        loop {
            thread::sleep(Duration::from_millis(20));
            if !flag.load(Ordering::SeqCst) {
                continue;
            }
            for s in pcm.iter_mut() {
                *s = (phase.sin() * 8_000.0) as i16;
                phase = (phase + 2.0 * PI * tone / SAMPLE_RATE as f32) % (2.0 * PI);
            }
            audio.write_capture(&pcm);
            audio.read_playback(&mut out);
            energy += out.iter().map(|s| (*s as f64).powi(2)).sum::<f64>();
            samples += out.len() as u64;
            if last_report.elapsed() >= Duration::from_secs(3) {
                let rms = (energy / samples.max(1) as f64).sqrt();
                println!("\n[AUDIO] received RMS {:.0} {}", rms, if rms > 100.0 { "(remote tone audible)" } else { "(silence)" });
                prompt();
                energy = 0.0;
                samples = 0;
                last_report = Instant::now();
            }
        }
    });

    prompt();
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        let line = line.trim();
        let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
        let rest = rest.trim();
        match cmd {
            "" => {}
            "/quit" => break,
            "/peers" => {
                let peers = node.list_peers();
                println!("--- {} peer(s) ---", peers.len());
                for p in peers {
                    let route = if p.hop_count <= 1 { "Direct".to_string() } else { format!("{} Hops", p.hop_count) };
                    println!("  {:<16} {}  {:<8} {}:{}", p.display_name, p.peer_id, route, p.ip_address, p.port);
                }
            }
            "/all" => match node.send_broadcast_message(rest) {
                Ok(_) => {}
                Err(e) => println!("error: {e}"),
            },
            "/loc" => {
                let mut it = rest.splitn(3, ' ');
                let (lat, lon) = (it.next().and_then(|v| v.parse().ok()), it.next().and_then(|v| v.parse().ok()));
                match (lat, lon) {
                    (Some(lat), Some(lon)) => {
                        let text = terralink_core::with_location(it.next().unwrap_or("").into(), lat, lon, None);
                        if let Err(e) = text.and_then(|t| node.send_broadcast_message(&t)) {
                            println!("error: {e}");
                        }
                    }
                    _ => println!("usage: /loc LAT LON [MESSAGE]"),
                }
            }
            "/dm" => match rest.split_once(' ') {
                Some((who, msg)) => {
                    let target = resolve_peer(&node, who).unwrap_or_else(|| who.to_string());
                    if let Err(e) = node.send_direct_message(&target, msg) {
                        println!("error: {e}");
                    }
                }
                None => println!("usage: /dm PEER MESSAGE"),
            },
            "/history" => {
                let peer = if rest.is_empty() { None } else { resolve_peer(&node, rest) };
                for m in node.history(peer.as_deref(), 20) {
                    println!("  [{}] {} (hops {}, {:?}): {}", m.timestamp_epoch, m.sender_name, m.hops, m.status, m.text);
                }
            }
            "/call" => {
                let mut parts = rest.split_whitespace();
                let who = parts.next().unwrap_or("");
                let mode = if parts.next() == Some("ptt") { CallMode::PushToTalk } else { CallMode::FullDuplex };
                match resolve_peer(&node, who) {
                    Some(p) => {
                        if let Err(e) = node.start_call(&p, mode) {
                            println!("call error: {e}");
                        }
                    }
                    None => println!("unknown peer"),
                }
            }
            "/accept" => {
                if let Err(e) = node.accept_call() {
                    println!("error: {e}");
                }
            }
            "/reject" => node.reject_call(),
            "/hangup" => node.end_call(),
            "/ptt" => node.set_ptt_transmitting(rest == "on"),
            "/mute" => node.set_mic_muted(rest == "on"),
            "/stats" => match node.call_stats() {
                Some(s) => println!(
                    "  {:?} {}s loss {:.1}% bitrate {:.1} kbps buffer {} ms tx {} rx {} transmitting {} muted {}",
                    s.mode, s.duration_secs, s.packet_loss_pct, s.bitrate_kbps, s.buffer_ms,
                    s.packets_sent, s.packets_received, s.transmitting, s.muted
                ),
                None => println!("  no active call"),
            },
            "/connect" => match rest.rsplit_once(':').and_then(|(ip, p)| p.parse().ok().map(|p| (ip, p))) {
                Some((ip, p)) => {
                    if let Err(e) = node.register_external_peer(ip, p) {
                        println!("error: {e}");
                    }
                }
                None => println!("usage: /connect IP:PORT"),
            },
            "/battery" => {
                let mut it = rest.split_whitespace();
                match it.next().and_then(|n| n.parse::<u8>().ok()) {
                    Some(n) => {
                        let charging = it.next() == Some("charging");
                        node.set_battery_status(n, charging);
                        println!("battery {n}%{}", if charging { " (charging)" } else { "" });
                    }
                    None => println!("usage: /battery N [charging]"),
                }
            }
            "/net" => node.set_network_mode(rest),
            "/sound" => {
                let mut it = rest.split_whitespace();
                let mode = match it.next() {
                    Some("on") => Some(SoundMode::Sound),
                    Some("vibrate") => Some(SoundMode::Vibrate),
                    Some("silent") => Some(SoundMode::Silent),
                    Some("dnd") => Some(SoundMode::DoNotDisturb),
                    _ => None,
                };
                match mode {
                    Some(m) => node.set_sound_status(m, it.next().and_then(|v| v.parse().ok()).unwrap_or(255)),
                    None => println!("usage: /sound on|vibrate|silent|dnd [VOLUME%]"),
                }
            }
            "/details" | "/verify" => match resolve_peer(&node, rest) {
                Some(pid) => {
                    if cmd == "/verify" {
                        if let Err(e) = node.set_peer_verified(&pid, true) {
                            println!("error: {e}");
                        }
                    }
                    let info = node.list_peers().into_iter().find(|p| p.peer_id == pid);
                    if let Some(p) = info {
                        println!(
                            "  {} · {} {} · {} · app {} · net '{}' · {} direct / {} reach · beacon {} s · sound {:?} {}%",
                            p.display_name,
                            p.device_brand,
                            p.device_model,
                            p.os_version,
                            p.app_version,
                            p.network_mode,
                            p.direct_neighbors,
                            p.reachable_peers,
                            p.beacon_interval_secs,
                            p.sound_mode,
                            p.volume_percent
                        );
                    }
                    match node.peer_details(&pid) {
                        Some(d) => println!(
                            "  safety {} {}\n  rtt {} · first contact {:?} · sent {} · received {} · calls {}",
                            d.safety_number.as_deref().unwrap_or("(key unknown)"),
                            if d.verified { "✓ verified" } else { "" },
                            d.rtt_ms.map(|r| format!("{r:.0} ms")).unwrap_or_else(|| "—".into()),
                            d.first_contact_epoch,
                            d.messages_sent,
                            d.messages_received,
                            d.calls
                        ),
                        None => println!("no details"),
                    }
                }
                None => println!("unknown peer"),
            },
            "/known" => {
                let known = node.known_peers();
                println!("--- {} known peer(s){} ---", known.len(), if node.trusted_only_mode() { " · trusted-only mode" } else { "" });
                for k in known {
                    let flags = [(k.is_trusted, "trusted"), (k.is_blocked, "BLOCKED"), (k.has_request, "request")]
                        .iter()
                        .filter(|(on, _)| *on)
                        .map(|(_, l)| *l)
                        .collect::<Vec<_>>()
                        .join(",");
                    println!(
                        "  {:<16} {}  seen {}×  last {}  {}:{}  {}",
                        k.display_name, short(&k.peer_id), k.connection_count, k.last_seen_epoch, k.last_ip, k.last_port, flags
                    );
                }
            }
            "/block" | "/unblock" | "/trust" | "/untrust" => match resolve_peer(&node, rest) {
                Some(pid) => {
                    let r = match cmd {
                        "/block" => node.set_peer_blocked(&pid, true),
                        "/unblock" => node.set_peer_blocked(&pid, false),
                        "/trust" => node.set_peer_trusted(&pid, true),
                        _ => node.set_peer_trusted(&pid, false),
                    };
                    match r {
                        Ok(()) => println!("{} {}", &cmd[1..], short(&pid)),
                        Err(e) => println!("error: {e}"),
                    }
                }
                None => println!("unknown peer"),
            },
            "/trustedonly" => {
                node.set_trusted_only_mode(rest == "on");
                println!("trusted-only mode {}", if node.trusted_only_mode() { "ON" } else { "off" });
            }
            "/flood" => {
                let (who, n) = rest.rsplit_once(' ').unwrap_or((rest, "20"));
                match (resolve_peer(&node, who), n.parse::<u32>()) {
                    (Some(pid), Ok(n)) => {
                        for i in 1..=n {
                            let _ = node.send_direct_message(&pid, &format!("flood {i}/{n}"));
                        }
                        println!("queued {n} messages to {}", short(&pid));
                    }
                    _ => println!("usage: /flood PEER N"),
                }
            }
            "/eco" => {
                node.set_beacon_interval(30);
                println!("beacons every 30 s");
            }
            "/emergency" => {
                node.set_beacon_interval(5);
                println!("beacons every 5 s");
            }
            _ => println!("unknown command"),
        }
        prompt();
    }
    node.stop();
    println!("node stopped");
}
