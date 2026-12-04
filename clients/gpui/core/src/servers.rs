//! The remote wheelds this app has added (ADR-0057), each a label and the addresses that reach it
//! (ADR-0062, `wheel_proto::hosts`): the list in the app's preferences, each credential in the Keychain under this app's own service, so no other program's item is
//! read and no cross-binary Keychain prompt appears; under any HOME but the account's own (a check's
//! scratch HOME) credentials go in a file instead (`store_for`). The local wheeld is built in and
//! never listed.
use crate::daemon::{Endpoint, socket};
use anyhow::{Context as _, Result, bail};
use serde::Deserialize;
use std::path::PathBuf;
use tungstenite::Message;
use wheel_proto::hosts::{SshTarget, host_of, port_of, port_text, query_value as escape};
use wheel_proto::{ClientMsg, ServerMsg};

/// The Keychain service each credential is kept under, the account being the server's id.
pub const KEYCHAIN_SERVICE: &str = "Wheel App Server";

/// The file credentials go in when `HOME` is not the account's home (a check's scratch HOME).
/// `project-verify/tools/mac-lib.sh` refuses to launch an app whose binary lacks this name.
pub const CREDENTIAL_FILE: &str = "wheel-gpui-server-credentials.json";

/// Where credentials are kept.
#[derive(Debug, PartialEq)]
pub enum Store {
    Keychain,
    /// A `0600` JSON map of server id to credential.
    File(PathBuf),
}

/// The Keychain only for the account's own home: under any other HOME macOS finds no default
/// keychain and puts a "Keychain Not Found" dialog on the person's screen inside the call itself.
pub fn store_for(home: Option<&std::path::Path>, account_home: Option<&std::path::Path>) -> Store {
    let same = |a: &std::path::Path, b: &std::path::Path| a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y);
    match (home, account_home) {
        (None, _) => Store::Keychain,
        (Some(h), Some(a)) if same(h, a) => Store::Keychain,
        (Some(h), _) => Store::File(h.join("Library/Application Support/wheel-gpui").join(CREDENTIAL_FILE)),
    }
}

/// The account's home directory from the user database, whatever `HOME` says.
fn account_home() -> Option<PathBuf> {
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    let mut buf = vec![0 as libc::c_char; 4096];
    let rc = unsafe { libc::getpwuid_r(libc::getuid(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if rc != 0 || out.is_null() || pw.pw_dir.is_null() {
        return None;
    }
    let dir = unsafe { std::ffi::CStr::from_ptr(pw.pw_dir) };
    Some(PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(dir.to_bytes())))
}

fn store() -> Store {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    store_for(home.as_deref(), account_home().as_deref())
}

fn read_map(file: &std::path::Path) -> Result<std::collections::BTreeMap<String, String>> {
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| format!("reading {}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", file.display())),
    }
}

fn write_map(file: &std::path::Path, map: &std::collections::BTreeMap<String, String>) -> Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("json.tmp");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(&serde_json::to_vec_pretty(map)?)?;
    std::fs::rename(&tmp, file).with_context(|| format!("writing {}", file.display()))
}

fn credential_get(store: &Store, id: &str) -> Result<String> {
    match store {
        Store::Keychain => {
            let bytes = security_framework::passwords::get_generic_password(KEYCHAIN_SERVICE, id).with_context(|| format!("reading {id}'s credential from the Keychain"))?;
            String::from_utf8(bytes).context("the credential is not text")
        }
        Store::File(file) => read_map(file)?.remove(id).with_context(|| format!("no credential for {id} in {}", file.display())),
    }
}

fn credential_set(store: &Store, id: &str, credential: &str) -> Result<()> {
    match store {
        Store::Keychain => security_framework::passwords::set_generic_password(KEYCHAIN_SERVICE, id, credential.as_bytes()).context("keeping the credential in the Keychain"),
        Store::File(file) => {
            let mut map = read_map(file)?;
            map.insert(id.to_string(), credential.to_string());
            write_map(file, &map)
        }
    }
}

fn credential_delete(store: &Store, id: &str) {
    match store {
        Store::Keychain => {
            let _ = security_framework::passwords::delete_generic_password(KEYCHAIN_SERVICE, id);
        }
        Store::File(file) => {
            if let Ok(mut map) = read_map(file)
                && map.remove(id).is_some()
            {
                let _ = write_map(file, &map);
            }
        }
    }
}

pub use wheel_proto::hosts::{Address, Host as Server, Route};

/// Record that `url` answered for server `id`; nothing is written when it already is the one.
pub fn answered(file: &std::path::Path, id: &str, url: &str) -> Result<()> {
    let mut list = read(file)?;
    match list.iter_mut().find(|s| s.id == id).is_some_and(|server| server.remember(url)) {
        true => save(file, &list),
        false => Ok(()),
    }
}

/// The code `wheel remote pair` prints.
#[derive(Deserialize)]
struct PairingCode {
    url: String,
    token: String,
    cert_sha256: String,
}

/// Where the list is kept: `WHEEL_GPUI_SERVERS_FILE` for a check, else the app's support folder.
pub fn default_file() -> PathBuf {
    std::env::var_os("WHEEL_GPUI_SERVERS_FILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support/wheel-gpui/servers.json"))
}

pub fn load(file: &std::path::Path) -> Vec<Server> {
    read(file).unwrap_or_default()
}

/// The list in `file`: empty when there is no file, an error when it cannot be read or parsed.
pub fn read(file: &std::path::Path) -> Result<Vec<Server>> {
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| format!("parsing {}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e).with_context(|| format!("reading {}", file.display())),
    }
}

pub fn save(file: &std::path::Path, list: &[Server]) -> Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(list)?)?;
    std::fs::rename(&tmp, file).with_context(|| format!("writing {}", file.display()))
}

/// The endpoint for `server` at the address to dial after `current` (`Server::next_after`), with
/// its credential read from the Keychain.
pub fn endpoint(server: &Server, current: Option<&str>) -> Result<Endpoint> {
    let Some(address) = server.next_after(current) else {
        bail!("{} has no address this app can dial yet: {}", server.label, server.addresses.iter().map(|a| a.url.as_str()).collect::<Vec<_>>().join(", "))
    };
    match address.route {
        Route::Ssh => Ok(Endpoint::ssh(&address.url, &server.id)),
        Route::Tailnet => {
            let credential = credential_get(&store(), &Route::tailnet_credential(&server.id))?;
            Endpoint::tailnet(&address.url, &server.id, &credential).with_context(|| format!("{} is not a tailnet address", address.url))
        }
        Route::Https => {
            let credential = credential_get(&store(), &server.id)?;
            Ok(Endpoint::remote(&address.url, &server.id, &credential, &address.fingerprint))
        }
    }
}

/// How long pairing waits for each answer.
const WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Pair with the wheeld whose pairing code is `code` (the JSON `wheel remote pair` prints), as
/// `device_name`; keep its credential and list it in `file`, replacing an entry with its id.
/// Blocks on the network: run it off the main thread.
/// `address`, when given, is the https:// or wss:// address the person typed: it is dialled and
/// kept in place of the code's, on the code's port when it names none.
pub fn pair(file: &std::path::Path, code: &str, device_name: &str, address: Option<&str>) -> Result<Server> {
    let code: PairingCode = serde_json::from_str(code.trim()).context("that is not a pairing code")?;
    if !code.url.starts_with("wss://") {
        bail!("the pairing code's address must start with wss://");
    }
    // The code's certificate pin, not the name, proves the wheeld at the typed address is the one
    // that printed the code: a name and the address the code names for one machine both pair.
    let url = match address {
        Some(address) => listener_url(address, &code.url).with_context(|| format!("{address} names no host"))?,
        None => code.url.clone(),
    };
    if code.cert_sha256.len() != 64 || !code.cert_sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("the pairing code's certificate fingerprint is not 64 hex digits");
    }
    let fingerprint = code.cert_sha256.to_ascii_lowercase();
    let ws = socket(&format!("{url}?pair={}&name={}", escape(&code.token), escape(device_name)), Some(&fingerprint))?;
    keep_paired(file, ws, Address { route: Route::Https, url, fingerprint, device: String::new() })
}

/// Add the wheeld at the tailnet address `url` as `device_name`: it asks for no code, since
/// Tailscale says who this is. Blocks on the network: run it off the main thread.
fn add_tailnet(file: &std::path::Path, url: &str, device_name: &str) -> Result<Server> {
    let socket_url = Route::tailnet_socket(url).with_context(|| format!("{url} is not a tailnet address"))?;
    let ws = socket(&format!("{socket_url}?pair=&name={}", escape(device_name)), None)?;
    keep_paired(file, ws, Address { route: Route::Tailnet, url: url.to_owned(), fingerprint: String::new(), device: String::new() })
}

/// Take the credential the pairing connection `ws` is sent and list its server under `address`.
fn keep_paired(file: &std::path::Path, mut ws: crate::daemon::Socket, mut address: Address) -> Result<Server> {
    let url = address.url.clone();
    if let Some(stream) = match ws.get_ref() {
        tungstenite::stream::MaybeTlsStream::Rustls(s) => Some(&s.sock),
        tungstenite::stream::MaybeTlsStream::Plain(s) => Some(s),
        _ => None,
    } {
        stream.set_read_timeout(Some(WAIT))?;
    }
    fn next(ws: &mut crate::daemon::Socket) -> Result<ServerMsg> {
        loop {
            match ws.read().context("waiting for wheeld")? {
                Message::Text(t) => {
                    if let Ok(m) = serde_json::from_str::<ServerMsg>(&t) {
                        return Ok(m);
                    }
                }
                Message::Close(_) => bail!("wheeld closed the connection"),
                _ => {}
            }
        }
    }
    // The server spends the token and sends the credential as the connection's first frame.
    let (device, credential, id) = loop {
        match next(&mut ws)? {
            ServerMsg::Paired { device, credential, server } => break (device, credential, server),
            ServerMsg::Error { message, .. } => bail!("wheeld refused to pair: {message}"),
            _ => {}
        }
    };
    // From here the server lists this app: every failure says which device.
    // A tailnet client that adds again gets the same device, and revoking it would lock this
    // machine out, so only a code's device is left to clean up.
    let route = address.route;
    let orphan = |why: String| match route {
        Route::Tailnet => anyhow::anyhow!("{why}; add the address again"),
        _ => anyhow::anyhow!("{why}; the server lists this app as {device}: run `wheel remote revoke {device}` there"),
    };
    if id.is_empty() {
        return Err(orphan(format!("the wheeld at {url} reports no id; restart it to update, then pair again")));
    }
    ws.send(Message::text(crate::daemon::frame(&ClientMsg::Status { req: Some(1) }))).map_err(|e| orphan(e.to_string()))?;
    let host = loop {
        match next(&mut ws).map_err(|e| orphan(format!("{e:#}")))? {
            ServerMsg::Status { host, .. } => break host,
            _ => continue,
        }
    };
    if host.id != id {
        return Err(orphan(format!("the wheeld paired as {id} reports {} in its status", host.id)));
    }
    let _ = ws.close(None);
    let store = store();
    let key = match address.route {
        Route::Tailnet => Route::tailnet_credential(&id),
        _ => id.clone(),
    };
    credential_set(&store, &key, &credential).map_err(|e| orphan(format!("{e:#}")))?;
    address.device = device.clone();
    let mut list = load(file);
    let before = list.clone();
    // Paired again: the label and the other addresses stay, this address is replaced or added.
    let server = match list.iter_mut().find(|s| s.id == id) {
        Some(held) => {
            held.pair_again(address);
            held.enabled = true;
            held.clone()
        }
        None => {
            let server = Server { id: id.clone(), label: host.name.clone(), addresses: vec![address], answered: Some(url), enabled: true };
            list.push(server.clone());
            server
        }
    };
    if let Err(why) = save(file, &list) {
        if !before.iter().any(|s| s.id == id) {
            credential_delete(&store, &key);
        }
        return Err(orphan(format!("{why:#}")));
    }
    Ok(server)
}

/// The wss:// listener at the https:// or wss:// address `typed`: its host, its port or else
/// the port of `coded` (the address a pairing code names), and `/ws`.
pub fn listener_url(typed: &str, coded: &str) -> Option<String> {
    let host = host_of(typed)?;
    let host = if host.contains(':') { format!("[{host}]") } else { host.to_owned() };
    Some(match port_of(typed).or(port_of(coded)) {
        Some(port) => format!("wss://{host}:{port}/ws"),
        None => format!("wss://{host}/ws"),
    })
}

/// Whether the saved `address` is the place `url`, read as `typed` reads it, names: the same
/// ssh:// login, or an https:// listener on the same host and, when `url` names one, port.
fn same_place(address: &Address, route: Route, url: &str) -> bool {
    match route {
        Route::Https | Route::Tailnet => {
            address.route == route
                && host_of(&address.url).zip(host_of(url)).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
                && port_of(url).is_none_or(|port| port_of(&address.url) == Some(port))
        }
        _ => address.url == url,
    }
}

/// What the Add Remote Host panel read from what was typed.
#[derive(Debug, PartialEq)]
pub enum Typed {
    /// An `ssh://user@host[:port]` login: added once its far end reports its wheeld.
    Ssh(String),
    /// An `https://` or `wss://` address: it asks for the code `wheel remote pair` prints there.
    Https(String),
    /// A tailnet node's address: added at once, with no code.
    Tailnet(String),
}

/// Read an address typed into the Add Remote Host panel, or say what is wrong with it; `list` is
/// the hosts already saved, none of which may hold it.
pub fn typed(list: &[Server], text: &str) -> std::result::Result<Typed, String> {
    let url = text.trim();
    let Some(route) = Route::of(url).filter(|_| host_of(url).is_some()) else {
        return Err("Type an ssh:// login or https:// address".into());
    };
    let typed = match route {
        Route::Ssh => match SshTarget::parse(url) {
            None => return Err("That is not an ssh://you@host address".into()),
            Some(target) if !target.destination.contains('@') => return Err(format!("Add the login: ssh://you@{}", target.destination)),
            Some(_) => Typed::Ssh(url.to_owned()),
        },
        // A mistyped port would otherwise be dropped and another one dialled in its place.
        Route::Https | Route::Tailnet if port_text(url).is_some() && port_of(url).is_none() => return Err("That port is not a number from 0 to 65535".into()),
        Route::Https => Typed::Https(url.to_owned()),
        Route::Tailnet => Typed::Tailnet(url.to_owned()),
    };
    match list.iter().find(|s| s.addresses.iter().any(|a| same_place(a, route, url))) {
        Some(held) => Err(format!("{} already has this address", held.label)),
        None => Ok(typed),
    }
}

/// Add the host at `url`, an ssh:// login or a tailnet address: neither asks for a code. Blocks
/// on the network: run it off the main thread.
pub fn add(file: &std::path::Path, url: &str, device_name: &str) -> Result<Server> {
    match Route::of(url) {
        Some(Route::Tailnet) => add_tailnet(file, url, device_name),
        _ => add_ssh(file, url),
    }
}

/// Add the host at the far end of the ssh:// address `url` to `file`: a host listed already (by
/// its id) gains the address and keeps its label, a new one is named for its wheeld. Blocks on
/// the network: run it off the main thread.
fn add_ssh(file: &std::path::Path, url: &str) -> Result<Server> {
    let (_, report) = crate::ssh::report(url)?;
    if report.server.is_empty() {
        bail!("the wheeld at {url} reports no id; restart it to update");
    }
    let address = Address { route: Route::Ssh, url: url.to_owned(), fingerprint: String::new(), device: String::new() };
    let mut list = read(file)?;
    let server = match list.iter_mut().find(|s| s.id == report.server) {
        Some(held) => {
            held.add_address(address);
            held.answered = Some(url.to_owned());
            held.enabled = true;
            held.clone()
        }
        None => {
            let server = Server { id: report.server.clone(), label: report.name.clone(), addresses: vec![address], answered: Some(url.to_owned()), enabled: true };
            list.push(server.clone());
            server
        }
    };
    save(file, &list)?;
    Ok(server)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_tells_no_list_from_an_unreadable_one() {
        let dir = std::env::temp_dir().join(format!("wheel-gpui-servers-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(read(&dir.join("missing.json")).unwrap().is_empty());
        let bad = dir.join("bad.json");
        std::fs::write(&bad, b"{not json").unwrap();
        assert!(read(&bad).is_err());
        assert!(load(&bad).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_code_that_is_not_wss_or_has_a_bad_fingerprint_is_refused_before_it_is_spent() {
        let file = std::env::temp_dir().join("wheel-gpui-servers-test.json");
        let bad = pair(&file, r#"{"url":"ws://127.0.0.1:1/ws","token":"t","cert_sha256":"00"}"#, "t", None).unwrap_err();
        assert!(format!("{bad:#}").contains("wss://"), "{bad:#}");
        let bad = pair(&file, r#"{"url":"wss://127.0.0.1:1/ws","token":"t","cert_sha256":"zz"}"#, "t", None).unwrap_err();
        assert!(format!("{bad:#}").contains("64 hex"), "{bad:#}");
    }

    #[test]
    fn the_list_round_trips() {
        let file = std::env::temp_dir().join(format!("wheel-gpui-servers-{}.json", std::process::id()));
        let list = vec![server(&["wss://h:1/ws", "ssh://me@box"], None)];
        save(&file, &list).unwrap();
        assert_eq!(load(&file), list);
        answered(&file, "a-1", "ssh://me@box").unwrap();
        assert_eq!(load(&file)[0].answered.as_deref(), Some("ssh://me@box"));
        answered(&file, "a-1", "wss://elsewhere/ws").unwrap();
        assert_eq!(load(&file)[0].answered.as_deref(), Some("ssh://me@box"), "an address not listed is never recorded");
        let _ = std::fs::remove_file(file);
    }

    fn server(urls: &[&str], answered: Option<&str>) -> Server {
        let addresses = urls.iter().map(|u| Address { route: Route::of(u).unwrap(), url: (*u).into(), fingerprint: String::new(), device: String::new() }).collect();
        Server { id: "a-1".into(), label: "dev".into(), addresses, answered: answered.map(Into::into), enabled: true }
    }

    #[test]
    fn a_scratch_home_never_reaches_the_keychain() {
        let real = std::path::Path::new("/Users/someone");
        let scratch = std::path::Path::new("/private/var/folders/x/wheel-check.abc/home");
        assert_eq!(store_for(Some(real), Some(real)), Store::Keychain);
        assert_eq!(store_for(None, Some(real)), Store::Keychain);
        assert_eq!(store_for(Some(scratch), Some(real)), Store::File(scratch.join("Library/Application Support/wheel-gpui").join(CREDENTIAL_FILE)));
        assert!(matches!(store_for(Some(scratch), None), Store::File(_)));
    }

    #[test]
    fn the_file_store_keeps_sets_and_deletes_a_credential_privately() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("wheel-cred-{}", std::process::id()));
        let store = store_for(Some(&dir), Some(std::path::Path::new("/nonexistent-real-home")));
        let Store::File(file) = &store else { panic!("expected the file store") };
        credential_set(&store, "srv1", "secret").unwrap();
        assert_eq!(credential_get(&store, "srv1").unwrap(), "secret");
        assert_eq!(std::fs::metadata(file).unwrap().permissions().mode() & 0o777, 0o600);
        credential_delete(&store, "srv1");
        assert!(credential_get(&store, "srv1").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn typed_reads_each_form_and_says_what_is_wrong() {
        let address = |route, url: &str| Address { route, url: url.into(), fingerprint: String::new(), device: String::new() };
        let held = Server { id: "a".into(), label: "box".into(), addresses: vec![address(Route::Ssh, "ssh://me@box"), address(Route::Https, "wss://box:7421/ws")], answered: None, enabled: true };
        let list = [held];
        assert_eq!(typed(&list, " ssh://me@other:22 "), Ok(Typed::Ssh("ssh://me@other:22".into())));
        assert_eq!(typed(&list, "https://other"), Ok(Typed::Https("https://other".into())));
        assert_eq!(typed(&list, "wss://other:7421/ws"), Ok(Typed::Https("wss://other:7421/ws".into())));
        assert_eq!(typed(&list, "ssh://other"), Err("Add the login: ssh://you@other".into()));
        assert_eq!(typed(&list, "ssh://-oProxyCommand=x"), Err("That is not an ssh://you@host address".into()));
        assert_eq!(typed(&list, "ssh://me@box"), Err("box already has this address".into()));
        assert_eq!(typed(&list, "https://BOX"), Err("box already has this address".into()));
        assert_eq!(typed(&list, "https://box:7421"), Err("box already has this address".into()));
        assert_eq!(typed(&list, "https://box:9"), Ok(Typed::Https("https://box:9".into())));
        assert_eq!(typed(&list, "other"), Err("Type an ssh:// login or https:// address".into()));
        assert_eq!(typed(&list, ""), Err("Type an ssh:// login or https:// address".into()));
        assert_eq!(typed(&list, "https://"), Err("Type an ssh:// login or https:// address".into()));
        assert_eq!(typed(&list, "https://other:742l"), Err("That port is not a number from 0 to 65535".into()));
        assert_eq!(typed(&list, "https://[::1]:74210/ws"), Err("That port is not a number from 0 to 65535".into()));
        assert_eq!(typed(&list, "https://n.tail1.ts.net"), Ok(Typed::Tailnet("https://n.tail1.ts.net".into())));
    }

    #[test]
    fn the_typed_address_is_dialled_on_the_codes_port_when_it_names_none() {
        assert_eq!(listener_url("https://mybox.local", "wss://100.1.2.3:7421/ws").as_deref(), Some("wss://mybox.local:7421/ws"));
        assert_eq!(listener_url("wss://mybox:9/x", "wss://100.1.2.3:7421/ws").as_deref(), Some("wss://mybox:9/ws"));
        assert_eq!(listener_url("https://[::1]", "wss://h/ws").as_deref(), Some("wss://[::1]/ws"));
        assert_eq!(listener_url("https://", "wss://h:1/ws"), None);
    }
}
