//! Discovery without help from the system, for Windows. Not for a Mac: there the system's own
//! service shares the port and gets the answers that phones send straight back.

use crate::{
    endpoint::{SERVICE_TYPE, TXT_KEY},
    error::{Error, Result},
};
use mdns_sd::{IfKind, ScopedIp, ServiceDaemon, ServiceEvent, ServiceInfo};
use std::{
    net::{SocketAddr, SocketAddrV6},
    thread,
};

fn daemon() -> Result<ServiceDaemon> {
    let d = ServiceDaemon::new().map_err(|_| Error::Internal)?;
    // Some devices are only heard over IPv6, so both stay on. By name too, because a loopback
    // interface can have an ordinary-looking address (fe80::1) that others would try in vain.
    d.disable_interface(vec![IfKind::LoopbackV4, IfKind::LoopbackV6, IfKind::Name("lo0".into())])
        .map_err(|_| Error::Internal)?;
    Ok(d)
}

fn service_type() -> String {
    format!("{SERVICE_TYPE}.local.")
}

/// Makes this device visible until it is dropped.
pub struct Announcer {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Announcer {
    pub fn start(service_name: &str, txt: &str, port: u16) -> Result<Self> {
        let daemon = daemon()?;
        let host = format!("{}.local.", service_name.to_ascii_lowercase());
        let info = ServiceInfo::new(&service_type(), service_name, &host, "", port, &[(TXT_KEY, txt)][..])
            .map_err(|_| Error::Internal)?
            .enable_addr_auto();
        let fullname = info.get_fullname().to_string();
        daemon.register(info).map_err(|_| Error::Internal)?;
        Ok(Self { daemon, fullname })
    }
}

impl Drop for Announcer {
    fn drop(&mut self) {
        // Says goodbye, so that others forget us now and not in a minute.
        if let Ok(done) = self.daemon.unregister(&self.fullname) {
            let _ = done.recv_timeout(std::time::Duration::from_millis(500));
        }
        let _ = self.daemon.shutdown();
    }
}

/// Raw, for `Hub::nearby` to read. The same device comes again when its details change.
#[derive(Clone, Debug)]
pub enum Found {
    Device { service_name: String, txt: String, addrs: Vec<SocketAddr> },
    Gone { service_name: String },
}

/// Looks for devices until it is dropped.
pub struct Browser {
    daemon: ServiceDaemon,
}

impl Browser {
    pub fn start(on_found: impl Fn(Found) + Send + 'static) -> Result<Self> {
        let daemon = daemon()?;
        let events = daemon.browse(&service_type()).map_err(|_| Error::Internal)?;
        let name_of = |fullname: &str| fullname.split('.').next().unwrap_or("").to_string();
        thread::Builder::new()
            .name("quickshare-browse".into())
            .spawn(move || {
                while let Ok(e) = events.recv() {
                    match e {
                        ServiceEvent::ServiceResolved(s) => {
                            let txt = s.txt_properties.get_property_val_str(TXT_KEY);
                            let addrs: Vec<SocketAddr> = s
                                .addresses
                                .iter()
                                .map(|a| match a {
                                    // Only means something together with its network interface.
                                    ScopedIp::V6(v6) => {
                                        SocketAddrV6::new(*v6.addr(), s.port, 0, v6.scope_id().index).into()
                                    }
                                    _ => SocketAddr::new(a.to_ip_addr(), s.port),
                                })
                                .collect();
                            if let (Some(txt), false) = (txt, addrs.is_empty()) {
                                on_found(Found::Device {
                                    service_name: name_of(&s.fullname),
                                    txt: txt.into(),
                                    addrs,
                                });
                            }
                        }
                        ServiceEvent::ServiceRemoved(_, fullname) => {
                            on_found(Found::Gone { service_name: name_of(&fullname) });
                        }
                        _ => {}
                    }
                }
            })
            .map_err(|_| Error::Internal)?;
        Ok(Self { daemon })
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.daemon.shutdown();
    }
}
