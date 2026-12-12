//! Zero-config discovery: periodic MessagePack beacons sent to the multicast group
//! 239.255.44.60:44600 *and* each interface's subnet broadcast address (some Android
//! hotspots drop multicast). Multicast membership is joined on every IPv4 interface,
//! because off-grid networks (Wi-Fi Direct, hotspots) usually have no default route.

use crate::{
    mesh::{DeviceMeta, PeerStatus},
    node::Inner,
    NetInterface,
};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, SockRef, Socket, Type};
use std::{
    collections::HashSet,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    net::UdpSocket,
    time::{sleep_until, Instant},
};

pub const MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(239, 255, 44, 60);
pub const DISCOVERY_PORT: u16 = 44600;
const BEACON_VERSION: u8 = 1;
/// During a burst, beacons go out this often.
const BURST_GAP: Duration = Duration::from_secs(2);
/// A burst lasts this long.
const BURST_FOR: Duration = Duration::from_secs(30);
/// A new neighbour starts a burst at most this often, so a busy room doesn't keep us fast.
const PEER_BURST_GAP: Duration = Duration::from_secs(60);

/// Fast beacons for a while after the network changes or a neighbour appears, so others hear us
/// at once; then back to the chosen interval. The beacon still advertises the chosen interval,
/// so peers' expiry times don't change.
#[derive(Default)]
pub(crate) struct BeaconBurst {
    until: Option<std::time::Instant>,
    last_peer: Option<std::time::Instant>,
}

impl BeaconBurst {
    pub(crate) fn start(&mut self, now: std::time::Instant) {
        self.until = Some(now + BURST_FOR);
    }

    /// A new neighbour appeared. True when that started a burst.
    pub(crate) fn peer_appeared(&mut self, now: std::time::Instant) -> bool {
        if self.last_peer.is_some_and(|t| now.saturating_duration_since(t) < PEER_BURST_GAP) {
            return false;
        }
        self.last_peer = Some(now);
        self.start(now);
        true
    }

    /// Time until the next beacon.
    pub(crate) fn gap(&self, interval: Duration, now: std::time::Instant) -> Duration {
        match self.until {
            Some(until) if now < until => BURST_GAP.min(interval),
            _ => interval,
        }
    }
}

#[derive(Serialize, Deserialize, Debug)]
struct Beacon {
    v: u8,
    peer_id: String,
    name: String,
    port: u16,
    /// Added in the telemetry update; older beacons decode with defaults (battery 255).
    #[serde(default)]
    meta: DeviceMeta,
    #[serde(default)]
    status: PeerStatus,
}

fn beacon_payload(inner: &Inner) -> Option<Vec<u8>> {
    rmp_serde::to_vec(&Beacon {
        v: BEACON_VERSION,
        peer_id: inner.id.clone(),
        name: inner.name(),
        port: inner.port,
        meta: inner.device_meta().clone(),
        status: inner.status(),
    })
    .ok()
}

pub fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

struct V4If {
    ip: Ipv4Addr,
    broadcast: Option<Ipv4Addr>,
}

fn ipv4_interfaces() -> Vec<V4If> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) if !v4.ip.is_loopback() => Some(V4If {
                ip: v4.ip,
                broadcast: v4.broadcast,
            }),
            _ => None,
        })
        .collect()
}

pub fn network_interfaces() -> Vec<NetInterface> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) if !v4.ip.is_loopback() => Some(NetInterface {
                name: i.name,
                ip_address: v4.ip.to_string(),
                prefix_len: u32::from(v4.netmask).count_ones() as u8,
            }),
            _ => None,
        })
        .collect()
}

/// This device's IPv4 networks as (address, netmask), loopback left out.
pub(crate) fn local_ipv4_nets() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) if !v4.ip.is_loopback() => Some((v4.ip, v4.netmask)),
            _ => None,
        })
        .collect()
}

fn bind_socket() -> std::io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    #[cfg(unix)]
    s.set_reuse_port(true)?;
    s.set_broadcast(true)?;
    s.set_multicast_loop_v4(true)?;
    s.set_nonblocking(true)?;
    s.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT).into())?;
    UdpSocket::from_std(s.into())
}

pub async fn run(inner: Arc<Inner>) {
    let socket = match bind_socket() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[terralink] discovery socket unavailable: {e}");
            return;
        }
    };
    let group = SocketAddr::V4(SocketAddrV4::new(MULTICAST_ADDR, DISCOVERY_PORT));
    let mut joined: HashSet<Ipv4Addr> = HashSet::new();
    let _ = socket.join_multicast_v4(MULTICAST_ADDR, Ipv4Addr::LOCALHOST);
    let mut interval_rx = inner.interval_watch();
    let mut buf = [0u8; 1024];
    let mut next = Instant::now();
    let mut last_ips: Option<HashSet<Ipv4Addr>> = None;

    loop {
        tokio::select! {
            _ = sleep_until(next) => {
                let ifaces = ipv4_interfaces();
                let ips: HashSet<Ipv4Addr> = ifaces.iter().map(|i| i.ip).collect();
                if last_ips.as_ref().is_some_and(|l| *l != ips) {
                    inner.start_burst();
                }
                last_ips = Some(ips);
                next = Instant::now() + inner.next_beacon_gap();
                // Rebuilt each time: name, battery and network mode change at runtime.
                let Some(payload) = beacon_payload(&inner) else { continue };
                for i in &ifaces {
                    if joined.insert(i.ip) {
                        let _ = socket.join_multicast_v4(MULTICAST_ADDR, i.ip);
                    }
                }
                joined.retain(|ip| ifaces.iter().any(|i| i.ip == *ip));
                let sref = SockRef::from(&socket);
                for i in &ifaces {
                    let _ = sref.set_multicast_if_v4(&i.ip);
                    let _ = socket.send_to(&payload, group).await;
                    if let Some(b) = i.broadcast {
                        let _ = socket.send_to(&payload, SocketAddrV4::new(b, DISCOVERY_PORT)).await;
                    }
                }
                // Same-host peers (and machines with no network at all) via loopback.
                let _ = sref.set_multicast_if_v4(&Ipv4Addr::LOCALHOST);
                let _ = socket.send_to(&payload, group).await;
            }
            r = interval_rx.changed() => {
                if r.is_err() { return; }
                next = Instant::now();
            }
            _ = inner.beacon_kick.notified() => next = Instant::now(),
            r = socket.recv_from(&mut buf) => {
                if let Ok((n, src)) = r {
                    if let Ok(b) = rmp_serde::from_slice::<Beacon>(&buf[..n]) {
                        if b.v == BEACON_VERSION && !inner.refused_recently(SocketAddr::new(src.ip(), b.port)) {
                            inner.on_neighbor_seen(b.peer_id, b.name, &b.meta, &b.status, src.ip(), b.port);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod burst_tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_burst_beacons_fast_then_falls_back_to_the_interval() {
        let t0 = Instant::now();
        let mut b = BeaconBurst::default();
        let eco = Duration::from_secs(30);
        assert_eq!(b.gap(eco, t0), eco);
        b.start(t0);
        assert_eq!(b.gap(eco, t0 + Duration::from_secs(29)), BURST_GAP);
        assert_eq!(b.gap(eco, t0 + BURST_FOR), eco);
        // Never slower than a faster chosen interval.
        b.start(t0);
        assert_eq!(b.gap(Duration::from_secs(1), t0), Duration::from_secs(1));
    }

    #[test]
    fn new_neighbours_start_a_burst_at_most_once_a_minute() {
        let t0 = Instant::now();
        let mut b = BeaconBurst::default();
        assert!(b.peer_appeared(t0));
        assert!(!b.peer_appeared(t0 + Duration::from_secs(59)));
        assert_eq!(b.gap(Duration::from_secs(30), t0 + Duration::from_secs(40)), Duration::from_secs(30));
        assert!(b.peer_appeared(t0 + PEER_BURST_GAP));
        // A network change still starts one inside that minute.
        b.start(t0 + Duration::from_secs(70));
        assert_eq!(b.gap(Duration::from_secs(30), t0 + Duration::from_secs(71)), BURST_GAP);
    }
}
