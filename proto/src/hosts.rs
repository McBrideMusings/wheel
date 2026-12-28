//! A saved remote host (ADR-0062): a label and the addresses that reach it, each with its route.
//! The Mac app and the `wheel` CLI keep their lists in these; the iPhone keeps the same shape.

use serde::{Deserialize, Serialize};

/// Whether `home` is the account's own, by the user database, whatever `HOME` says (unset counts as
/// own). Only then does a client keep credentials in the Keychain: under any other HOME macOS finds
/// no default keychain and puts a "Keychain Not Found" dialog on the person's screen.
pub fn is_account_home(home: Option<&std::path::Path>, account_home: Option<&std::path::Path>) -> bool {
    let same = |a: &std::path::Path, b: &std::path::Path| a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y);
    match (home, account_home) {
        (None, _) => true,
        (Some(h), Some(a)) => same(h, a),
        (Some(_), None) => false,
    }
}

/// The account's home directory from the user database, whatever `HOME` says.
pub fn account_home() -> Option<std::path::PathBuf> {
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    let mut buf = vec![0 as libc::c_char; 4096];
    let rc = unsafe { libc::getpwuid_r(libc::getuid(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if rc != 0 || out.is_null() || pw.pw_dir.is_null() {
        return None;
    }
    let dir = unsafe { std::ffi::CStr::from_ptr(pw.pw_dir) };
    Some(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(dir.to_bytes()).into())
}

/// How a client reaches a wheeld at an address (ADR-0062).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Route {
    /// `ssh://[user@]host[:port]`: the person's ssh forwards wheeld's local listener.
    Ssh,
    /// `https://<node>.<tailnet>.ts.net`: wheeld's own tailnet node.
    Tailnet,
    /// Any other `https://` or `wss://`: the remote listener and this app's device credential.
    Https,
}

impl Route {
    /// The WebSocket address of wheeld behind a tailnet `url`.
    pub fn tailnet_socket(url: &str) -> Option<String> {
        if Route::of(url) != Some(Route::Tailnet) {
            return None;
        }
        let rest = url.split_once("://")?.1;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        Some(format!("wss://{authority}/ws"))
    }

    /// The name a tailnet credential for the server `id` is kept under: its own, since neither
    /// that nor a paired credential opens the other's listener.
    pub fn tailnet_credential(id: &str) -> String {
        format!("{id}-7a11")
    }

    /// The route `url` takes, or None for a scheme no route reads.
    pub fn of(url: &str) -> Option<Route> {
        let (scheme, _) = url.split_once("://")?;
        let host = host_of(url).unwrap_or_default();
        match scheme.to_ascii_lowercase().as_str() {
            "ssh" => Some(Route::Ssh),
            "https" | "wss" if host.to_ascii_lowercase().trim_end_matches('.').ends_with(".ts.net") => Some(Route::Tailnet),
            "https" | "wss" => Some(Route::Https),
            _ => None,
        }
    }
}

/// The host an address names, without its scheme, login, port or path: `box` for
/// `ssh://me@box:22` and `wss://box:7421/ws`, `::1` for `https://[::1]/`.
pub fn host_of(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    let host = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    Some(host).filter(|h| !h.is_empty())
}

/// The port an address names, or None when it names none or one that is no port.
pub fn port_of(url: &str) -> Option<u16> {
    port_text(url)?.parse().ok()
}

/// What follows the host's `:` in an address, whether or not it reads as a port.
pub fn port_text(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let hostport = authority.rsplit('@').next()?;
    match hostport.strip_prefix('[') {
        Some(v6) => v6.split_once(']')?.1.strip_prefix(':'),
        None => Some(hostport.rsplit_once(':')?.1),
    }
}

/// What `wheel remote local` prints on the far end of an ssh:// address: how a client whose ssh
/// forwards to that machine reaches its wheeld's local listener.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SshReport {
    /// The port wheeld's local listener takes on the remote's loopback.
    pub port: u16,
    /// wheeld's client token there; ssh's own authentication already admitted the caller.
    pub token: String,
    /// `status.host.id`.
    pub server: String,
    /// `status.host.name`.
    pub name: String,
}

/// Where an `ssh://[user@]host[:port]` address leads: the destination ssh takes and its port.
#[derive(Clone, Debug, PartialEq)]
pub struct SshTarget {
    /// `user@host`, or `host`.
    pub destination: String,
    pub port: Option<u16>,
}

/// The `wheel` an ssh:// address runs on its far end: on PATH, then `~/.local/bin`, or
/// `WHEEL_SSH_REMOTE_WHEEL` (a check points it at a build and a throwaway wheeld); with
/// `remote local` it is the command ssh runs there.
pub fn remote_local_command() -> String {
    let wheel = std::env::var("WHEEL_SSH_REMOTE_WHEEL").unwrap_or_else(|_| r#"PATH="$PATH:$HOME/.local/bin" wheel"#.into());
    format!("{wheel} remote local")
}

/// How long ssh's forward has to come up once the far end has answered the report.
pub const FORWARD_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// The last non-empty line of what ssh wrote to stderr, for an error.
pub fn last_line(text: &[u8]) -> String {
    String::from_utf8_lossy(text).lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_owned()
}

/// Read what `ssh <destination> "<remote_local_command()>"` ended with: its exit code, stdout
/// and stderr. Every client reads the report this way, so they say the same thing for a host.
pub fn read_report(destination: &str, code: Option<i32>, stdout: &[u8], stderr: &[u8]) -> Result<SshReport, String> {
    match code {
        Some(0) => {}
        Some(127) => return Err(format!("{destination} has no `wheel` on PATH or in ~/.local/bin; install Wheel's command line there")),
        Some(255) => return Err(format!("ssh {destination}: {}", last_line(stderr))),
        _ => return Err(format!("`wheel remote local` on {destination}: {}", last_line(stderr))),
    }
    serde_json::from_slice(stdout).map_err(|e| format!("`wheel remote local` on {destination} printed no report ({e}); update Wheel there"))
}

impl SshTarget {
    /// The options every ssh call for this target takes, before the destination: never prompt
    /// (the route reads no answer from a person), give up on a host that does not answer, end a
    /// session whose host went quiet (slept, left the network) within about a minute, as a remote
    /// link's TCP keepalive does, and the port when the address names one.
    pub fn options(&self) -> Vec<String> {
        let mut options = ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3"].map(String::from).to_vec();
        if let Some(port) = self.port {
            options.extend(["-p".to_owned(), port.to_string()]);
        }
        options
    }

    pub fn parse(url: &str) -> Option<SshTarget> {
        let rest = url.strip_prefix("ssh://")?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let (user, hostport) = match authority.rsplit_once('@') {
            Some((user, hostport)) => (Some(user), hostport),
            None => (None, authority),
        };
        let (host, port) = match hostport.strip_prefix('[') {
            Some(v6) => {
                let (host, after) = v6.split_once(']')?;
                (host, after.strip_prefix(':'))
            }
            None => match hostport.rsplit_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (hostport, None),
            },
        };
        if host.is_empty() || host.starts_with('-') || user.is_some_and(|u| u.is_empty() || u.starts_with('-')) {
            return None;
        }
        let port = match port {
            Some(p) => Some(p.parse().ok()?),
            None => None,
        };
        let destination = match user {
            Some(user) => format!("{user}@{host}"),
            None => host.to_owned(),
        };
        Some(SshTarget { destination, port })
    }
}

/// One way to reach a host.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Address {
    pub route: Route,
    /// What the person typed, or the pairing code's `wss://host:port/ws`.
    pub url: String,
    /// Plain https only: SHA-256 of the certificate pinned when it paired, lowercase hex.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fingerprint: String,
    /// Plain https only: the device id the server lists this client as, for `wheel remote revoke` there.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device: String,
}

/// One saved remote wheeld: a label and the addresses that reach it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Host {
    /// `status.host.id`: what a client keys the host and its credential by.
    pub id: String,
    /// What the client calls it: typed, else the name the wheeld reported when it was added.
    pub label: String,
    /// Tried in order, from the one that answered last.
    pub addresses: Vec<Address>,
    /// The url of the address that answered last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
}
fn yes() -> bool {
    true
}

impl Host {
    /// The addresses in the order to try them: the one that answered last, then the rest as listed.
    pub fn order(&self) -> Vec<&Address> {
        let first = self.addresses.iter().position(|a| Some(&a.url) == self.answered.as_ref()).unwrap_or(0);
        self.addresses[first..].iter().take(1).chain(self.addresses.iter().enumerate().filter(|(i, _)| *i != first).map(|(_, a)| a)).collect()
    }

    /// The address to dial after `current` failed: the next one in `order()`, wrapping; the first
    /// when `current` is None or no longer listed.
    pub fn next_after(&self, current: Option<&str>) -> Option<&Address> {
        let order = self.order();
        let at = current.and_then(|url| order.iter().position(|a| a.url == url));
        match at {
            Some(i) => order.get((i + 1) % order.len()).copied(),
            None => order.first().copied(),
        }
    }

    /// Keep a pairing's `address` as the one that answered. One wheeld's remote listener has one
    /// certificate and this device's newest credential, so after a plain-https pairing every https
    /// address takes its pin and device; the one at its url is replaced, or added last.
    pub fn pair_again(&mut self, address: Address) {
        for held in self.addresses.iter_mut().filter(|a| a.route == Route::Https && address.route == Route::Https) {
            held.fingerprint = address.fingerprint.clone();
            held.device = address.device.clone();
        }
        self.answered = Some(address.url.clone());
        match self.addresses.iter_mut().find(|a| a.url == address.url) {
            Some(same) => *same = address,
            None => self.addresses.push(address),
        }
    }

    /// Keep `address` unless the host lists its url already; true when it was added.
    pub fn add_address(&mut self, address: Address) -> bool {
        if self.addresses.iter().any(|a| a.url == address.url) {
            return false;
        }
        self.addresses.push(address);
        true
    }

    /// Record that `url` answered; false when it already was the one or is not listed.
    pub fn remember(&mut self, url: &str) -> bool {
        if self.answered.as_deref() == Some(url) || !self.addresses.iter().any(|a| a.url == url) {
            return false;
        }
        self.answered = Some(url.to_owned());
        true
    }

    /// The device id a plain-https address was given, for `wheel remote revoke` on the server.
    pub fn device(&self) -> Option<&str> {
        self.addresses.iter().map(|a| a.device.as_str()).find(|d| !d.is_empty())
    }
}

/// `text` percent-encoded as a URL query value (a pairing token, a device name).
pub fn query_value(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The request target of `GET /file` for `path`, a relative one read against `cwd`.
pub fn file_target(path: &str, cwd: Option<&str>) -> String {
    let cwd = cwd.map(|c| format!("&cwd={}", query_value(c))).unwrap_or_default();
    format!("/file?path={}{cwd}", query_value(path))
}

/// The header of `GET /file`'s reply naming the file read, encoded as [`query_value`] does.
pub const FILE_PATH_HEADER: &str = "wheel-path";

/// What [`query_value`] encoded.
pub fn from_query_value(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let hex = [bytes.next(), bytes.next()].map(|b| b.and_then(|b| (b as char).to_digit(16)));
        if let [Some(high), Some(low)] = hex {
            out.push((high * 16 + low) as u8);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Why a wheeld refused a connection, from the body of its HTTP reply, when it gave one.
pub fn refusal(body: Option<&[u8]>) -> Option<String> {
    let text = std::str::from_utf8(body?).ok()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{file_target, from_query_value, query_value, refusal};

    #[test]
    fn a_file_target_encodes_what_a_query_would_split_on() {
        assert_eq!(file_target("a b&c+d.png", Some("/x")), "/file?path=a%20b%26c%2Bd.png&cwd=%2Fx");
        assert_eq!(file_target("/a.png", None), "/file?path=%2Fa.png");
        assert_eq!(from_query_value(&query_value("/é b%.png")), "/é b%.png");
    }

    #[test]
    fn a_refusal_is_the_reply_text() {
        assert_eq!(refusal(Some(b" this machine was revoked\n")).as_deref(), Some("this machine was revoked"));
        assert_eq!(refusal(Some(b"")), None);
        assert_eq!(refusal(None), None);
    }

    use super::*;

    fn host(urls: &[&str], answered: Option<&str>) -> Host {
        let addresses = urls.iter().map(|u| Address { route: Route::of(u).unwrap(), url: (*u).into(), fingerprint: String::new(), device: String::new() }).collect();
        Host { id: "a-1".into(), label: "dev".into(), addresses, answered: answered.map(Into::into), enabled: true }
    }

    #[test]
    fn an_address_names_its_route() {
        assert_eq!(Route::of("ssh://me@box:2222"), Some(Route::Ssh));
        assert_eq!(Route::of("https://wheel-mac.tail1234.ts.net"), Some(Route::Tailnet));
        assert_eq!(Route::tailnet_socket("https://wheel-mac.tail1234.ts.net/").as_deref(), Some("wss://wheel-mac.tail1234.ts.net/ws"));
        assert_eq!(Route::tailnet_socket("https://example.com"), None);
        assert_eq!(Route::of("wss://user@Wheel-Mac.Tail1234.TS.NET:443/ws"), Some(Route::Tailnet));
        assert_eq!(Route::of("wss://10.0.0.2:7430/ws"), Some(Route::Https));
        assert_eq!(Route::of("https://[fd7a::1]:7430"), Some(Route::Https));
        assert_eq!(Route::of("https://ts.net.example.com"), Some(Route::Https));
        assert_eq!(Route::of("ftp://box"), None);
        assert_eq!(Route::of("box"), None);
    }

    #[test]
    fn the_address_that_answered_is_tried_first_then_the_rest_in_order() {
        let urls = |h: &Host| h.order().iter().map(|a| a.url.clone()).collect::<Vec<_>>();
        assert_eq!(urls(&host(&["wss://a/ws", "wss://b/ws", "wss://c/ws"], Some("wss://b/ws"))), ["wss://b/ws", "wss://a/ws", "wss://c/ws"]);
        assert_eq!(urls(&host(&["wss://a/ws", "wss://b/ws"], None)), ["wss://a/ws", "wss://b/ws"]);
        assert_eq!(urls(&host(&["wss://a/ws", "wss://b/ws"], Some("wss://gone/ws"))), ["wss://a/ws", "wss://b/ws"]);
        assert!(host(&[], None).order().is_empty());
    }

    #[test]
    fn dialling_walks_that_order_wrapping() {
        let h = host(&["ssh://me@a", "wss://b/ws", "https://n.t.ts.net"], Some("wss://b/ws"));
        assert_eq!(h.next_after(None).unwrap().url, "wss://b/ws");
        assert_eq!(h.next_after(Some("wss://b/ws")).unwrap().url, "ssh://me@a");
        assert_eq!(h.next_after(Some("ssh://me@a")).unwrap().url, "https://n.t.ts.net");
        assert_eq!(h.next_after(Some("https://n.t.ts.net")).unwrap().url, "wss://b/ws");
        assert_eq!(h.next_after(Some("wss://gone/ws")).unwrap().url, "wss://b/ws");
        assert!(host(&[], None).next_after(None).is_none());
    }

    #[test]
    fn adding_a_tailnet_address_leaves_the_https_pins_alone() {
        let mut h = host(&["wss://a/ws"], None);
        h.addresses[0].fingerprint = "f1".into();
        h.addresses[0].device = "d1".into();
        h.pair_again(Address { route: Route::Tailnet, url: "https://n.t.ts.net".into(), fingerprint: String::new(), device: "d2".into() });
        assert_eq!((h.addresses[0].fingerprint.as_str(), h.addresses[0].device.as_str()), ("f1", "d1"));
        assert_eq!(h.addresses[1].device, "d2");
        assert_eq!(h.answered.as_deref(), Some("https://n.t.ts.net"));
    }

    #[test]
    fn an_ssh_address_names_its_destination_and_port() {
        let t = |u| SshTarget::parse(u);
        assert_eq!(t("ssh://me@box:2222"), Some(SshTarget { destination: "me@box".into(), port: Some(2222) }));
        assert_eq!(t("ssh://box"), Some(SshTarget { destination: "box".into(), port: None }));
        assert_eq!(t("ssh://me@[fd7a::1]:22/"), Some(SshTarget { destination: "me@fd7a::1".into(), port: Some(22) }));
        // Nothing that ssh would read as an option.
        assert_eq!(t("ssh://-oProxyCommand=x"), None);
        assert_eq!(t("ssh://-l@box"), None);
        assert_eq!(t("ssh://me@box:port"), None);
        assert_eq!(t("ssh://"), None);
        assert_eq!(t("https://box"), None);
    }

    #[test]
    fn pairing_again_repins_every_https_address_and_names_the_new_device() {
        let mut h = host(&["wss://a/ws", "ssh://me@a", "wss://b/ws"], None);
        h.pair_again(Address { route: Route::Https, url: "wss://c/ws".into(), fingerprint: "f2".into(), device: "d2".into() });
        assert_eq!(h.addresses.iter().map(|a| a.url.as_str()).collect::<Vec<_>>(), ["wss://a/ws", "ssh://me@a", "wss://b/ws", "wss://c/ws"]);
        assert!(h.addresses.iter().filter(|a| a.route == Route::Https).all(|a| a.fingerprint == "f2" && a.device == "d2"));
        assert_eq!(h.addresses[1].fingerprint, "");
        assert_eq!(h.device(), Some("d2"));
        assert_eq!(h.answered.as_deref(), Some("wss://c/ws"));
        assert!(h.remember("wss://a/ws"));
        assert!(!h.remember("wss://a/ws"));
        assert!(!h.remember("wss://gone/ws"));
    }

    #[test]
    fn read_report_names_each_failure() {
        let ok = br#"{"port":7420,"token":"t","server":"id","name":"box"}"#;
        assert_eq!(read_report("me@h", Some(0), ok, b"").unwrap().port, 7420);
        assert!(read_report("me@h", Some(127), b"", b"").unwrap_err().contains("has no `wheel`"));
        assert_eq!(read_report("me@h", Some(255), b"", b"warn\nPermission denied\n\n").unwrap_err(), "ssh me@h: Permission denied");
        assert!(read_report("me@h", Some(0), b"old wheel", b"").unwrap_err().contains("update Wheel there"));
        assert!(read_report("me@h", None, b"", b"killed").unwrap_err().ends_with("killed"));
    }

    #[test]
    fn host_of_drops_scheme_login_port_and_path() {
        assert_eq!(host_of("ssh://me@box:22"), Some("box"));
        assert_eq!(host_of("wss://box.lan:7421/ws?x=1"), Some("box.lan"));
        assert_eq!(host_of("https://[::1]:8/"), Some("::1"));
        assert_eq!(host_of("https://"), None);
        assert_eq!(host_of("box"), None);
        assert_eq!(port_of("ssh://me@box:22"), Some(22));
        assert_eq!(port_of("https://[::1]:8/"), Some(8));
        assert_eq!(port_of("https://box/"), None);
        assert_eq!(port_of("https://[::1]/"), None);
    }
}
