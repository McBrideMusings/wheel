//! The remote listener announced with mDNS/DNS-SD, so a client on the same network can find this
//! wheeld (ADR-0062). Dropping the [`Announcement`] withdraws it.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use mdns_sd::{DaemonEvent, IfKind, IfPredicate, ServiceDaemon, ServiceInfo};

pub(crate) const SERVICE_TYPE: &str = "_wheel._tcp.local.";

/// The most bytes one DNS label, which the instance name is, can hold.
const LABEL_MAX: usize = 63;

pub(crate) struct Announcement {
    daemon: ServiceDaemon,
    fullname: String,
}

/// The record for a listener bound to `bound`, and whether its addresses are every interface's.
/// None for a loopback listener, which no other machine reaches.
fn record(bound: SocketAddr, name: &str, id: &str) -> mdns_sd::Result<Option<ServiceInfo>> {
    let ip = bound.ip().to_canonical();
    if ip.is_loopback() {
        return Ok(None);
    }
    let name = &name[..name.floor_char_boundary(LABEL_MAX)];
    // A host name of wheeld's own, so it never claims the machine's `<hostname>.local`, which the
    // system's responder owns with its own addresses.
    let host = format!("wheel-{id}.local.");
    let txt = [("id", id)];
    let info = if ip.is_unspecified() {
        ServiceInfo::new(SERVICE_TYPE, name, &host, "", bound.port(), &txt[..])?.enable_addr_auto()
    } else {
        ServiceInfo::new(SERVICE_TYPE, name, &host, ip, bound.port(), &txt[..])?
    };
    Ok(Some(info))
}

/// The interface addresses a listener bound to `bound` does not answer on.
fn unreachable(bound: SocketAddr) -> Vec<IfKind> {
    let mut not = vec![
        IfKind::LoopbackV4,
        IfKind::LoopbackV6,
        // An IPv6 link-local address needs a scope id to dial, as `remote_info` leaves it out.
        IfKind::Predicate(IfPredicate::new(
            |i| matches!(i.ip(), IpAddr::V6(v6) if v6.is_unicast_link_local()),
        )),
    ];
    // `0.0.0.0` takes IPv4 only; `[::]` takes both.
    if bound.ip().is_ipv4() {
        not.push(IfKind::IPv6);
    }
    not
}

/// Announce the listener bound to `bound` as `name`; None when it is bound to loopback.
pub(crate) fn start(
    bound: SocketAddr,
    name: &str,
    id: &str,
) -> mdns_sd::Result<Option<Announcement>> {
    let Some(info) = record(bound, name, id)? else {
        return Ok(None);
    };
    let daemon = ServiceDaemon::new()?;
    daemon.disable_interface(unreachable(bound))?;
    // What the responder cannot do, it says only here.
    let events = daemon.monitor()?;
    std::thread::Builder::new()
        .name("mdns-events".into())
        .spawn(move || {
            while let Ok(event) = events.recv() {
                if let DaemonEvent::Error(error) = event {
                    tracing::warn!(%error, "mdns announcement failed");
                }
            }
        })
        .map_err(|e| mdns_sd::Error::Msg(e.to_string()))?;
    let fullname = info.get_fullname().to_string();
    daemon.register(info)?;
    tracing::info!(service = %fullname, port = bound.port(), "wheeld announced with mdns");
    Ok(Some(Announcement { daemon, fullname }))
}

impl Drop for Announcement {
    /// Send the goodbye and stop the responder, waiting a moment so it goes out before the process.
    fn drop(&mut self) {
        let wait = Duration::from_secs(1);
        let withdrawn = self
            .daemon
            .unregister(&self.fullname)
            .map(|done| done.recv_timeout(wait));
        match withdrawn {
            Ok(Ok(_)) => tracing::info!(service = %self.fullname, "mdns announcement withdrawn"),
            Ok(Err(error)) => {
                tracing::warn!(service = %self.fullname, %error, "mdns announcement not withdrawn")
            }
            Err(error) => {
                tracing::warn!(service = %self.fullname, %error, "mdns announcement not withdrawn")
            }
        }
        if let Ok(stopped) = self.daemon.shutdown() {
            let _ = stopped.recv_timeout(wait);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loopback_listener_has_no_record() {
        for bound in ["127.0.0.1:7421", "[::1]:7421", "[::ffff:127.0.0.1]:7421"] {
            assert!(
                record(bound.parse().unwrap(), "box", "id-1")
                    .unwrap()
                    .is_none(),
                "{bound}"
            );
        }
    }

    #[test]
    fn the_record_holds_the_name_port_and_id_alone() {
        let info = record("192.168.1.5:7421".parse().unwrap(), &"é".repeat(40), "id-1")
            .unwrap()
            .unwrap();
        // Cut to what a DNS label holds, on a character boundary.
        assert_eq!(
            info.get_fullname(),
            format!("{}.{SERVICE_TYPE}", "é".repeat(31))
        );
        assert_eq!(info.get_port(), 7421);
        let txt: Vec<_> = info
            .get_properties()
            .iter()
            .map(|p| (p.key(), p.val_str()))
            .collect();
        assert_eq!(txt, [("id", "id-1")]);
        assert_eq!(info.get_addresses().len(), 1);
    }
}
