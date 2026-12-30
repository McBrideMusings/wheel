//! Devices the Connections page offers: what Tailscale lists and what announces `_wheel._tcp` on the
//! local network.
use crate::servers::Server;
use serde_json::Value;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};
use wheel_proto::hosts::host_of;

/// The service wheeld announces while its remote listener runs; TXT `id=` is its server id.
pub const SERVICE: &str = "_wheel._tcp.local.";
/// The remote listener's default port, probed on tailnet devices.
const LISTENER_PORT: u16 = 7430;
const PROBE: Duration = Duration::from_millis(1500);
const BROWSE: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub system: Option<&'static str>,
    pub via: &'static str,
    /// What adding it types; None when no Wheel was found there.
    pub address: Option<String>,
}

/// A Linux or Mac device on the tailnet that is online, or one of wheeld's own `wheel-` nodes.
#[derive(Clone, Debug, PartialEq)]
pub struct Peer {
    pub dns: String,
    pub ip: String,
    pub system: &'static str,
}

impl Peer {
    fn short(&self) -> &str {
        self.dns.split('.').next().unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Probe {
    pub ssh: bool,
    pub listener: bool,
    pub https: bool,
}

/// A wheeld announced on the local network.
#[derive(Clone, Debug, PartialEq)]
pub struct Announced {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub id: String,
}

/// This machine's own names and the peers worth probing, from `tailscale status --json`.
pub fn parse_status(json: &str) -> (Vec<String>, Vec<Peer>) {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return Default::default() };
    let peer = |p: &Value| {
        let dns = p["DNSName"].as_str()?.trim_end_matches('.').to_ascii_lowercase();
        let system = match p["OS"].as_str()? {
            "linux" => "Linux",
            "macOS" => "macOS",
            _ => return None,
        };
        let ip = p["TailscaleIPs"][0].as_str()?.to_owned();
        Some(Peer { dns, ip, system })
    };
    let own = peer(&v["Self"]).map(|p| vec![p.short().to_owned(), p.dns.clone(), p.ip.clone(), format!("wheel-{}", p.short())]).unwrap_or_default();
    let peers = v["Peer"].as_object().map(|m| m.values().filter(|p| p["Online"].as_bool() == Some(true)).filter_map(peer).collect()).unwrap_or_default();
    (own, peers)
}

/// Whether `list` already holds a device known by any of `names` or the server id `id`.
fn listed(list: &[Server], names: &[&str], id: &str) -> bool {
    let is = |a: &str| names.iter().any(|n| !n.is_empty() && a.trim_end_matches('.').eq_ignore_ascii_case(n));
    list.iter().any(|s| (!id.is_empty() && s.id == id) || is(&s.label) || s.addresses.iter().any(|a| host_of(&a.url).is_some_and(is)))
}

/// One row per device not yet listed: the ones running Wheel first, then those that answer ssh.
pub fn merge(list: &[Server], own: &[String], peers: &[(Peer, Probe)], announced: &[Announced]) -> Vec<Found> {
    let mine = |name: &str| own.iter().any(|o| o.eq_ignore_ascii_case(name.trim_end_matches('.')));
    let mut found = Vec::new();
    let node_of = |p: &Peer| peers.iter().find(|(n, probe)| probe.https && n.short() == format!("wheel-{}", p.short()));
    for (p, probe) in peers {
        let short = p.short();
        // A `wheel-x` node is x's wheeld, shown on x's row; alone it is its own row.
        if let Some(of) = short.strip_prefix("wheel-") {
            if !probe.https || peers.iter().any(|(o, _)| o.short() == of) || mine(short) || listed(list, &[of, short, &p.dns, &p.ip], "") {
                continue;
            }
            found.push(Found { name: of.to_owned(), system: Some(p.system), via: "Tailscale", address: Some(format!("https://{}", p.dns)) });
            continue;
        }
        let node = node_of(p).map(|(n, _)| n);
        let node_name = format!("wheel-{short}");
        if mine(short) || listed(list, &[short, &p.dns, &p.ip, &node_name, node.map_or("", |n| &n.dns)], "") {
            continue;
        }
        let address = node.map(|n| format!("https://{}", n.dns)).or_else(|| probe.listener.then(|| format!("https://{}:{LISTENER_PORT}", p.ip)));
        // Service nodes on a tailnet answer nothing; a Mac is a machine with or without ssh.
        if address.is_some() || probe.ssh || p.system == "macOS" {
            found.push(Found { name: short.to_owned(), system: Some(p.system), via: "Tailscale", address });
        }
    }
    for a in announced {
        let host = a.host.trim_end_matches('.');
        // wheeld announces a host name of its own, so the machine is known by the instance name.
        let short = a.name.split('.').next().unwrap_or_default().to_ascii_lowercase();
        let address = Some(format!("https://{host}:{}", a.port));
        if mine(&short) || mine(&a.id) || listed(list, &[&short, host, &a.name], &a.id) {
            continue;
        }
        // A device the tailnet already shows keeps one row, and takes this address if it had none.
        if let Some(f) = found.iter_mut().find(|f| f.name == short) {
            if f.address.is_none() {
                (f.address, f.via) = (address, "Local network");
            }
            continue;
        }
        found.push(Found { name: a.name.clone(), system: None, via: "Local network", address });
    }
    found.sort_by_key(|f| (f.address.is_none(), f.name.to_ascii_lowercase()));
    found
}

fn answers(host: &str, port: u16) -> bool {
    (host, port).to_socket_addrs().ok().into_iter().flatten().any(|a| TcpStream::connect_timeout(&a, PROBE).is_ok())
}

/// `WHEEL_TAILSCALE` names the program; a check's scratch HOME without it runs none.
fn tailscale_status(scratch: bool) -> Result<String, String> {
    let programs = match std::env::var("WHEEL_TAILSCALE") {
        Ok(p) => vec![p],
        Err(_) if scratch => return Err("A check's HOME asks no Tailscale".into()),
        Err(_) => ["/Applications/Tailscale.app/Contents/MacOS/Tailscale", "/opt/homebrew/bin/tailscale", "/usr/local/bin/tailscale"].map(str::to_owned).to_vec(),
    };
    let Some(program) = programs.iter().find(|p| std::path::Path::new(p).exists()) else {
        return Err("Tailscale is not installed".into());
    };
    // Without this the Mac app's binary starts its window instead of acting as the command.
    let out = std::process::Command::new(program).args(["status", "--json"]).env("TAILSCALE_BE_CLI", "1").output().map_err(|e| format!("Tailscale did not run: {e}"))?;
    let json = String::from_utf8_lossy(&out.stdout).into_owned();
    let state = serde_json::from_str::<Value>(&json).ok().and_then(|v| v["BackendState"].as_str().map(str::to_owned));
    match state.as_deref() {
        Some("Running") => Ok(json),
        Some(state) => Err(format!("Tailscale is not connected ({state})")),
        None => Err(format!("Tailscale failed: {}", String::from_utf8_lossy(&out.stderr).trim())),
    }
}

/// This machine's own short name, so it is never offered to itself.
fn own_name() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is writable for the length given.
    if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
        return None;
    }
    let name = std::ffi::CStr::from_bytes_until_nul(&buf).ok()?.to_str().ok()?;
    name.split('.').next().map(str::to_ascii_lowercase)
}

fn browse() -> Vec<Announced> {
    let Ok(daemon) = mdns_sd::ServiceDaemon::new() else { return vec![] };
    let mut found: Vec<Announced> = Vec::new();
    if let Ok(events) = daemon.browse(SERVICE) {
        let until = Instant::now() + BROWSE;
        while let Ok(event) = events.recv_deadline(until) {
            if let mdns_sd::ServiceEvent::ServiceResolved(info) = event {
                let name = info.get_fullname().trim_end_matches(SERVICE).trim_end_matches('.').to_owned();
                let a = Announced { name, host: info.get_hostname().to_owned(), port: info.get_port(), id: info.get_property_val_str("id").unwrap_or_default().to_owned() };
                if !found.contains(&a) {
                    found.push(a);
                }
            }
        }
    }
    let _ = daemon.shutdown();
    found
}

/// Look on the tailnet and the local network for devices `list` lacks; `ids` are the server ids
/// already connected, this Mac's own included. Blocks for a few seconds:
/// run it off the main thread. A scratch HOME (a check) sends nothing on the local network, which
/// would raise macOS's permission dialog.
pub fn look(list: &[Server], ids: Vec<String>, scratch: bool) -> (Vec<Found>, Option<String>) {
    std::thread::scope(|scope| {
        let lan = scope.spawn(move || if scratch { vec![] } else { browse() });
        let (json, note) = match tailscale_status(scratch) {
            Ok(json) => (json, None),
            Err(note) => (String::new(), Some(note)),
        };
        let (mut own, peers) = parse_status(&json);
        own.extend(own_name().into_iter().chain(ids));
        let probes: Vec<_> = peers.into_iter().map(|p| {
            scope.spawn(move || {
                let node = p.short().starts_with("wheel-");
                let probe = Probe {
                    ssh: !node && answers(&p.ip, 22),
                    listener: !node && answers(&p.ip, LISTENER_PORT),
                    https: node && answers(&p.ip, 443),
                };
                (p, probe)
            })
        }).collect();
        let peers: Vec<_> = probes.into_iter().filter_map(|t| t.join().ok()).collect();
        (merge(list, &own, &peers, &lan.join().unwrap_or_default()), note)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::servers::Address;
    use wheel_proto::hosts::Route;

    fn peer(name: &str) -> Peer {
        Peer { dns: format!("{name}.t.ts.net"), ip: format!("100.0.0.{}", name.len()), system: "Linux" }
    }

    #[test]
    fn offers_what_is_not_listed_and_greys_what_runs_no_wheel() {
        let dev = Server { id: "d".into(), label: "dev".into(), addresses: vec![Address { route: Route::Ssh, url: "ssh://me@dev".into(), fingerprint: String::new(), device: String::new() }], answered: None, enabled: true };
        let (no, ssh, https) = (Probe::default(), Probe { ssh: true, ..Default::default() }, Probe { https: true, ..Default::default() });
        let peers = [(peer("dev"), ssh), (peer("wheel-dev"), https), (peer("agent"), ssh), (peer("wheel-agent"), https), (peer("tower"), ssh), (peer("idp"), no)];
        let lan = [Announced { name: "tower".into(), host: "wheel-t.local.".into(), port: 7430, id: "t".into() }, Announced { name: "dev".into(), host: "wheel-d.local.".into(), port: 7430, id: "d".into() }];
        let rows: Vec<_> = merge(&[dev.clone()], &[], &peers, &[]).into_iter().map(|f| (f.name, f.address)).collect();
        assert_eq!(rows, [("agent".to_owned(), Some("https://wheel-agent.t.ts.net".to_owned())), ("tower".to_owned(), None)]);
        let with_lan = merge(&[dev], &[], &peers, &lan);
        assert_eq!(with_lan.len(), 2);
        assert_eq!(with_lan[1].address.as_deref(), Some("https://wheel-t.local:7430"));
        // A tailnet peer that answers nothing still gets its row from the local network.
        let quiet = merge(&[], &[], &[(peer("studio"), no)], &[Announced { name: "studio".into(), host: "wheel-s.local.".into(), port: 7430, id: "s".into() }]);
        assert_eq!(quiet.len(), 1);
        // This Mac's own wheeld, announced under a name of the person's choosing, is known by its id.
        let own = Announced { name: "Studio Server".into(), host: "wheel-m.local.".into(), port: 7430, id: "m".into() };
        assert!(merge(&[], &["m".into()], &[], &[own]).is_empty());
    }

    #[test]
    fn status_keeps_online_linux_and_mac_peers() {
        let json = r#"{"Self":{"DNSName":"mac.t.ts.net.","OS":"macOS","TailscaleIPs":["100.1.1.1"]},"Peer":{
            "a":{"DNSName":"box.t.ts.net.","OS":"linux","Online":true,"TailscaleIPs":["100.1.1.2"]},
            "b":{"DNSName":"off.t.ts.net.","OS":"linux","Online":false,"TailscaleIPs":["100.1.1.3"]},
            "c":{"DNSName":"phone.t.ts.net.","OS":"iOS","Online":true,"TailscaleIPs":["100.1.1.4"]}}}"#;
        let (own, peers) = parse_status(json);
        assert!(own.contains(&"mac".to_owned()));
        assert_eq!(peers.iter().map(Peer::short).collect::<Vec<_>>(), ["box"]);
    }
}
