//! What the apps show about a peer: one set of rules, so Android and the Mac always agree.
//!
//! The apps map [`RouteKind`] and [`BatteryLevel`] to their own icons and colours, and show
//! these strings as they are.

use crate::{mesh::RelayCall, LinkKind, PeerInfo, SoundMode};

/// How a peer is reached, for its icon and colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub enum RouteKind {
    /// Direct, over Wi-Fi, a hotspot, Wi-Fi Direct or a LAN: everything works, calls too.
    Wifi,
    /// Direct, over a Bluetooth link: messages, and calls with peers on 0.6.0 or later.
    Bluetooth,
    /// Direct, over a LoRa radio: short texts only, slow.
    Lora,
    /// Through other peers.
    #[default]
    Mesh,
    /// Through other peers, crossing a LoRa link on the way: short texts only, slow.
    MeshLora,
}

/// How full a peer's battery is, for its colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub enum BatteryLevel {
    /// Not reported (an older version, or a device without a battery).
    #[default]
    Unknown,
    Charging,
    /// 15% or less.
    Critical,
    /// 30% or less.
    Low,
    Normal,
}

/// Everything the apps say about a peer, worked out from its [`PeerInfo`].
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(rename_all = "camelCase"))]
pub struct PeerStatus {
    pub route: RouteKind,
    /// One hop away: on Wi-Fi, Bluetooth or LoRa.
    pub is_direct: bool,
    /// Calls and walkie-talkie work: a direct IP link, a Bluetooth link to a 0.6.0+ peer, or a
    /// route of up to 3 Wi-Fi/Bluetooth hops where every device is on 0.7.0+.
    pub can_call: bool,
    /// "Call", or why calls aren't possible.
    pub call_hint: String,
    /// "realme · Android 16 · ~3 m": the second line of a peer row.
    pub subtitle: String,
    /// "Bluetooth · ~3 m", "3 hops · via LoRa": under a peer on the mesh map.
    pub map_caption: String,
    /// "realme (Android 16) · ~12 m (-68 dBm)": the chat title's second line, after the
    /// encryption note. Empty when nothing is known.
    pub chat_detail: String,
    /// "Bluetooth link", "Direct P2P · 192.168.1.4:45001", …
    pub route_label: String,
    /// "Fair · Bluetooth -80 dBm": the signal bars and why.
    pub route_quality: String,
    /// "~12 m", "Very close (under 1 m)", "3 hops · out of direct range", …
    pub distance_label: String,
    /// "-68 dBm · Good", "No Bluetooth reading", "Relayed".
    pub signal_label: String,
    /// "realme RMX3085", or "Unknown".
    pub device_name: String,
    pub battery_label: String,
    pub battery_level: BatteryLevel,
    pub sound_label: String,
    /// An incoming call or message will probably not be heard.
    pub is_quiet: bool,
    pub beacon_label: String,
}

pub const VOICE_NEEDS_WIFI: &str = "Voice calls need Wi-Fi or Bluetooth";
pub const VOICE_NEEDS_UPDATE: &str = "Bluetooth calls need TerraLink 0.6.0 or later on both devices";
pub const VOICE_RELAY_NEEDS_UPDATE: &str = "Calls through relays need TerraLink 0.7.0 or later on every device";
pub const VOICE_TOO_FAR: &str = "Too far for a call (more than 3 hops)";
const VOICE_NEEDS_RELAY_LINKS: &str = "Calls through relays need Wi-Fi or Bluetooth on every hop";
const NO_RSSI: i16 = -127;

/// Works out what the apps show about `p` (whose own `status` is ignored), for a peer whose
/// calls can't be relayed.
#[cfg(test)]
pub fn peer_status(p: &PeerInfo) -> PeerStatus {
    peer_status_with(p, RelayCall::No)
}

/// Works out what the apps show about `p`; `relay` says whether a call to it can be relayed.
pub fn peer_status_with(p: &PeerInfo, relay: RelayCall) -> PeerStatus {
    let is_direct = p.hop_count <= 1;
    let route = match p.link_kind {
        LinkKind::Bluetooth if is_direct => RouteKind::Bluetooth,
        LinkKind::Lora if is_direct => RouteKind::Lora,
        _ if !is_direct && p.slow_route => RouteKind::MeshLora,
        _ if !is_direct => RouteKind::Mesh,
        _ => RouteKind::Wifi,
    };
    // Calls and walkie-talkie: IP, Bluetooth when the peer is new enough, or relays.
    let ble_voice = crate::mesh::understands_ble_voice(&p.app_version);
    let can_call = route == RouteKind::Wifi
        || (route == RouteKind::Bluetooth && ble_voice)
        || (route == RouteKind::Mesh && relay == RelayCall::Ok);
    let call_hint = match route {
        _ if can_call => "Call",
        RouteKind::Mesh if relay == RelayCall::TooFar => VOICE_TOO_FAR,
        RouteKind::Mesh if relay == RelayCall::NeedsUpdate => VOICE_RELAY_NEEDS_UPDATE,
        RouteKind::Mesh => VOICE_NEEDS_RELAY_LINKS,
        RouteKind::Bluetooth => VOICE_NEEDS_UPDATE,
        _ => VOICE_NEEDS_WIFI,
    }
    .to_string();
    let has_rssi = is_direct && p.rssi_dbm > NO_RSSI;
    let near = short_distance(is_direct, p.estimated_meters);
    let hops = p.hop_count;

    let place = match route {
        RouteKind::Bluetooth => near.clone().unwrap_or_else(|| "Bluetooth link".into()),
        RouteKind::Lora => "LoRa radio link".into(),
        RouteKind::Wifi => near.clone().unwrap_or_else(|| p.ip_address.clone()),
        RouteKind::MeshLora => "via LoRa".into(),
        RouteKind::Mesh => "via mesh relay".into(),
    };
    let device_label = join(&[&p.device_brand, &p.os_version], " · ");
    let subtitle = join(&[&device_label, &place], " · ");

    let map_caption = match route {
        RouteKind::Mesh => format!("{hops} hops"),
        RouteKind::MeshLora => format!("{hops} hops · via LoRa"),
        _ => {
            let kind = match route {
                RouteKind::Bluetooth => "Bluetooth",
                RouteKind::Lora => "LoRa",
                _ => "Direct",
            };
            join(&[kind, near.as_deref().unwrap_or("")], " · ")
        }
    };

    let device = if !p.device_brand.is_empty() && !p.os_version.is_empty() {
        format!("{} ({})", p.device_brand, p.os_version)
    } else {
        format!("{}{}", p.device_brand, p.os_version)
    };
    let dist = near.as_ref().map(|d| format!("{d} ({} dBm)", p.rssi_dbm)).unwrap_or_default();
    let chat_detail = join(&[&device, &dist], " · ");

    let route_label = match route {
        RouteKind::Bluetooth if can_call => "Bluetooth link".into(),
        RouteKind::Bluetooth => "Bluetooth link · calls need an update".into(),
        RouteKind::Lora => "LoRa radio link · text only".into(),
        RouteKind::MeshLora => format!("Via mesh and LoRa · {hops} hops · text only"),
        RouteKind::Mesh if can_call => format!("Via mesh · {hops} hops · calls work"),
        RouteKind::Mesh => format!("Via mesh · {hops} hops"),
        RouteKind::Wifi if p.ip_address.is_empty() => "Direct P2P".into(),
        RouteKind::Wifi => format!("Direct P2P · {}:{}", p.ip_address, p.port),
    };

    let bars = p.signal_bars.min(3);
    let word = ["No route", "Weak", "Fair", "Strong"][bars as usize];
    let route_quality = if bars == 0 {
        word.to_string()
    } else {
        let why = match route {
            RouteKind::Lora => "LoRa link".into(),
            RouteKind::MeshLora => format!("{hops} hops, crosses LoRa"),
            RouteKind::Mesh => format!("{hops} hops"),
            RouteKind::Bluetooth if has_rssi => format!("Bluetooth {} dBm", p.rssi_dbm),
            RouteKind::Bluetooth => "Bluetooth".into(),
            RouteKind::Wifi => "Wi-Fi".into(),
        };
        format!("{word} · {why}")
    };

    let distance_label = match (&near, route) {
        _ if !is_direct => {
            format!("{hops} hops · {}", if p.slow_route { "via LoRa" } else { "out of direct range" })
        }
        (Some(d), _) if d == VERY_CLOSE => "Very close (under 1 m)".into(),
        (Some(d), _) => d.clone(),
        (None, RouteKind::Bluetooth) => "Bluetooth · no signal reading".into(),
        (None, RouteKind::Lora) => "LoRa radio link".into(),
        (None, _) => "Direct · no signal reading".into(),
    };

    let signal_label = if has_rssi {
        format!("{} dBm · {}", p.rssi_dbm, signal_quality(p.rssi_dbm))
    } else if is_direct {
        "No Bluetooth reading".into()
    } else {
        "Relayed".into()
    };

    let name = join(&[&p.device_brand, &p.device_model], " ");
    PeerStatus {
        route,
        is_direct,
        can_call,
        call_hint,
        subtitle,
        map_caption,
        chat_detail,
        route_label,
        route_quality,
        distance_label,
        signal_label,
        device_name: if name.is_empty() { "Unknown".into() } else { name },
        battery_label: battery_label(p.battery_percent, p.battery_charging),
        battery_level: battery_level(p.battery_percent, p.battery_charging),
        sound_label: sound_label(p.sound_mode, p.volume_percent),
        is_quiet: sound_is_quiet(p.sound_mode, p.volume_percent),
        beacon_label: beacon_label(p.beacon_interval_secs),
    }
}

const VERY_CLOSE: &str = "very close";

/// Whole metres below 10 m, then rounded to 5 m. None without a reading or for relayed peers.
fn short_distance(is_direct: bool, meters: f32) -> Option<String> {
    if !is_direct || meters < 0.0 {
        return None;
    }
    Some(if meters < 1.0 {
        VERY_CLOSE.into()
    } else if meters < 10.0 {
        format!("~{} m", meters.round() as i32)
    } else {
        format!("~{} m", (meters / 5.0).round() as i32 * 5)
    })
}

fn signal_quality(rssi: i16) -> &'static str {
    match rssi {
        r if r >= -60 => "Excellent",
        r if r >= -70 => "Good",
        r if r >= -80 => "Fair",
        _ => "Weak",
    }
}

/// "60%", "60% · Charging", or "Not reported" (255).
pub fn battery_label(percent: u8, charging: bool) -> String {
    match percent {
        p if p > 100 => "Not reported".into(),
        p if charging => format!("{p}% · Charging"),
        p => format!("{p}%"),
    }
}

pub fn battery_level(percent: u8, charging: bool) -> BatteryLevel {
    match percent {
        p if p > 100 => BatteryLevel::Unknown,
        _ if charging => BatteryLevel::Charging,
        p if p <= 15 => BatteryLevel::Critical,
        p if p <= 30 => BatteryLevel::Low,
        _ => BatteryLevel::Normal,
    }
}

/// "On · 60%", "Vibrate only", "Silent", "Do Not Disturb", "Not reported".
pub fn sound_label(mode: SoundMode, volume: u8) -> String {
    match mode {
        SoundMode::Sound if volume > 100 => "On".into(),
        SoundMode::Sound if volume == 0 => "Volume 0% · won't hear calls".into(),
        SoundMode::Sound => format!("On · {volume}%"),
        SoundMode::Vibrate => "Vibrate only".into(),
        SoundMode::Silent => "Silent".into(),
        SoundMode::DoNotDisturb => "Do Not Disturb".into(),
        SoundMode::Unknown => "Not reported".into(),
    }
}

/// True when an incoming call or message will probably not be heard.
pub fn sound_is_quiet(mode: SoundMode, volume: u8) -> bool {
    match mode {
        SoundMode::Vibrate | SoundMode::Silent | SoundMode::DoNotDisturb => true,
        SoundMode::Sound => volume == 0,
        SoundMode::Unknown => false,
    }
}

/// "Emergency · every 5 s", "Eco · every 30 s", …
pub fn beacon_label(secs: u32) -> String {
    match secs {
        0 => "Unknown".into(),
        s if s <= 5 => format!("Emergency · every {s} s"),
        s if s >= 30 => format!("Eco · every {s} s"),
        s => format!("Every {s} s"),
    }
}

/// "Just now", "42 s ago", "5 min ago", "3 h ago", or "—" for 0. None from a day on: the apps
/// then show the date in the phone's own format.
pub fn relative_time(epoch: u64, now: u64) -> Option<String> {
    if epoch == 0 {
        return Some("—".into());
    }
    let s = now.saturating_sub(epoch);
    match s {
        s if s < 10 => Some("Just now".into()),
        s if s < 60 => Some(format!("{s} s ago")),
        s if s < 3600 => Some(format!("{} min ago", s / 60)),
        s if s < 86_400 => Some(format!("{} h ago", s / 3600)),
        _ => None,
    }
}

/// The non-empty parts, joined.
fn join(parts: &[&str], sep: &str) -> String {
    parts.iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(sep)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer() -> PeerInfo {
        PeerInfo {
            peer_id: "p".into(),
            display_name: "Aisyah".into(),
            ip_address: "192.168.1.4".into(),
            port: 45001,
            hop_count: 1,
            route_parent: String::new(),
            link_kind: LinkKind::Ip,
            slow_route: false,
            last_seen_epoch: 0,
            first_seen_epoch: 0,
            device_brand: "realme".into(),
            device_model: "RMX3085".into(),
            os_version: "Android 16".into(),
            app_version: "0.5.3".into(),
            rssi_dbm: NO_RSSI,
            estimated_meters: -1.0,
            battery_percent: 255,
            battery_charging: false,
            beacon_interval_secs: 5,
            network_mode: "Wi-Fi".into(),
            direct_neighbors: 0,
            reachable_peers: 0,
            sound_mode: SoundMode::Unknown,
            volume_percent: 255,
            avatar: 0,
            signal_bars: 3,
            status: PeerStatus::default(),
        }
    }

    #[test]
    fn wifi_neighbours_can_be_called() {
        let s = peer_status(&peer());
        assert_eq!(s.route, RouteKind::Wifi);
        assert!(s.is_direct && s.can_call);
        assert_eq!(s.call_hint, "Call");
        assert_eq!(s.subtitle, "realme · Android 16 · 192.168.1.4");
        assert_eq!(s.route_label, "Direct P2P · 192.168.1.4:45001");
        assert_eq!(s.route_quality, "Strong · Wi-Fi");
        assert_eq!(s.distance_label, "Direct · no signal reading");
        assert_eq!(s.signal_label, "No Bluetooth reading");
        assert_eq!(s.map_caption, "Direct");
        assert_eq!(s.chat_detail, "realme (Android 16)");
        assert_eq!(s.device_name, "realme RMX3085");
        assert_eq!(s.beacon_label, "Emergency · every 5 s");
    }

    #[test]
    fn relayed_peers_can_be_called_up_to_3_hops_on_0_7_0() {
        let mut p = peer();
        p.hop_count = 2;
        p.link_kind = LinkKind::Relayed;
        p.ip_address.clear();
        p.app_version = "0.7.0".into();
        let s = peer_status_with(&p, RelayCall::Ok);
        assert!(s.can_call);
        assert_eq!(s.route_label, "Via mesh · 2 hops · calls work");
        let s = peer_status_with(&p, RelayCall::NeedsUpdate);
        assert!(!s.can_call);
        assert_eq!(s.call_hint, VOICE_RELAY_NEEDS_UPDATE);
        p.hop_count = 4;
        let s = peer_status_with(&p, RelayCall::TooFar);
        assert!(!s.can_call);
        assert_eq!(s.call_hint, VOICE_TOO_FAR);
        // Over LoRa, relays never carry voice.
        p.hop_count = 2;
        p.slow_route = true;
        assert!(!peer_status_with(&p, RelayCall::No).can_call);
    }

    #[test]
    fn bluetooth_neighbours_call_from_0_6_0() {
        let mut p = peer();
        p.link_kind = LinkKind::Bluetooth;
        p.ip_address.clear();
        p.rssi_dbm = -68;
        p.estimated_meters = 12.4;
        p.signal_bars = 2;
        let s = peer_status(&p);
        assert_eq!(s.route, RouteKind::Bluetooth);
        // The test peer runs 0.5.3: messages only.
        assert!(!s.can_call);
        assert_eq!(s.call_hint, VOICE_NEEDS_UPDATE);
        assert_eq!(s.subtitle, "realme · Android 16 · ~10 m");
        assert_eq!(s.map_caption, "Bluetooth · ~10 m");
        assert_eq!(s.chat_detail, "realme (Android 16) · ~10 m (-68 dBm)");
        assert_eq!(s.route_quality, "Fair · Bluetooth -68 dBm");
        assert_eq!(s.signal_label, "-68 dBm · Good");
        assert_eq!(s.route_label, "Bluetooth link · calls need an update");

        // From 0.6.0 calls and walkie-talkie run over the link.
        p.app_version = "0.6.0".into();
        let s = peer_status(&p);
        assert!(s.can_call);
        assert_eq!(s.call_hint, "Call");
        assert_eq!(s.route_label, "Bluetooth link");

        p.estimated_meters = 0.6;
        assert_eq!(peer_status(&p).distance_label, "Very close (under 1 m)");
        p.estimated_meters = 6.4;
        assert_eq!(peer_status(&p).distance_label, "~6 m");
    }

    #[test]
    fn relayed_peers_by_route() {
        let mut p = peer();
        p.hop_count = 3;
        p.link_kind = LinkKind::Relayed;
        p.ip_address.clear();
        p.rssi_dbm = -60; // a relayed peer's reading is never shown
        p.estimated_meters = 2.0;
        p.signal_bars = 1;
        let s = peer_status(&p);
        assert_eq!(s.route, RouteKind::Mesh);
        assert!(!s.is_direct && !s.can_call);
        assert_eq!(s.call_hint, VOICE_NEEDS_RELAY_LINKS);
        assert_eq!(s.subtitle, "realme · Android 16 · via mesh relay");
        assert_eq!(s.map_caption, "3 hops");
        assert_eq!(s.distance_label, "3 hops · out of direct range");
        assert_eq!(s.signal_label, "Relayed");
        assert_eq!(s.route_quality, "Weak · 3 hops");
        assert_eq!(s.chat_detail, "realme (Android 16)");

        p.slow_route = true;
        let s = peer_status(&p);
        assert_eq!(s.route, RouteKind::MeshLora);
        assert_eq!(s.call_hint, VOICE_NEEDS_WIFI);
        assert_eq!(s.map_caption, "3 hops · via LoRa");
        assert_eq!(s.route_label, "Via mesh and LoRa · 3 hops · text only");
        assert_eq!(s.route_quality, "Weak · 3 hops, crosses LoRa");
    }

    #[test]
    fn lora_neighbours_and_older_versions() {
        let mut p = peer();
        p.link_kind = LinkKind::Lora;
        p.slow_route = true;
        p.device_brand.clear();
        p.os_version.clear();
        p.device_model.clear();
        let s = peer_status(&p);
        assert_eq!(s.route, RouteKind::Lora);
        assert!(!s.can_call);
        assert_eq!(s.subtitle, "LoRa radio link");
        assert_eq!(s.distance_label, "LoRa radio link");
        assert_eq!(s.route_quality, "Strong · LoRa link");
        assert_eq!(s.chat_detail, "");
        assert_eq!(s.device_name, "Unknown");

        p.signal_bars = 0;
        assert_eq!(peer_status(&p).route_quality, "No route");
    }

    #[test]
    fn battery_sound_beacon_and_time() {
        assert_eq!(battery_label(255, false), "Not reported");
        assert_eq!(battery_label(60, true), "60% · Charging");
        assert_eq!(battery_level(255, true), BatteryLevel::Unknown);
        assert_eq!(battery_level(10, true), BatteryLevel::Charging);
        assert_eq!(battery_level(15, false), BatteryLevel::Critical);
        assert_eq!(battery_level(30, false), BatteryLevel::Low);
        assert_eq!(battery_level(31, false), BatteryLevel::Normal);

        assert_eq!(sound_label(SoundMode::Sound, 255), "On");
        assert_eq!(sound_label(SoundMode::Sound, 60), "On · 60%");
        assert_eq!(sound_label(SoundMode::Sound, 0), "Volume 0% · won't hear calls");
        assert!(sound_is_quiet(SoundMode::Sound, 0));
        assert!(sound_is_quiet(SoundMode::DoNotDisturb, 80));
        assert!(!sound_is_quiet(SoundMode::Unknown, 0));

        assert_eq!(beacon_label(0), "Unknown");
        assert_eq!(beacon_label(15), "Every 15 s");
        assert_eq!(beacon_label(30), "Eco · every 30 s");

        assert_eq!(relative_time(0, 1000).as_deref(), Some("—"));
        assert_eq!(relative_time(1000, 1005).as_deref(), Some("Just now"));
        assert_eq!(relative_time(1000, 1042).as_deref(), Some("42 s ago"));
        assert_eq!(relative_time(1000, 1000 + 300).as_deref(), Some("5 min ago"));
        assert_eq!(relative_time(1000, 1000 + 3 * 3600).as_deref(), Some("3 h ago"));
        assert_eq!(relative_time(1000, 1000 + 86_400), None);
        assert_eq!(relative_time(2000, 1000).as_deref(), Some("Just now"), "clock skew");
    }
}
