//! The servers this `wheel` has added (ADR-0057), each a label and the addresses that reach it
//! (ADR-0062, `wheel_proto::hosts`): the list in `~/.wheel/servers.toml`, each server's credential in the macOS Keychain
//! (a `0600` file beside the list elsewhere, and on macOS under any HOME but the account's own). The local wheeld is
//! built in and never listed.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The label that always names the local wheeld.
pub const LOCAL: &str = "local";

pub use wheel_proto::hosts::{Address, Host as Server, Route};
#[cfg(target_os = "macos")]
use wheel_proto::hosts::is_account_home;
use wheel_proto::hosts::account_home;

#[derive(Default, Serialize, Deserialize)]
struct ListFile {
    #[serde(default, rename = "server")]
    servers: Vec<Server>,
}

/// Where the list lives: `WHEEL_SERVERS_FILE`, else `~/.wheel/servers.toml`.
pub fn path() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("WHEEL_SERVERS_FILE").filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    Ok(Path::new(&home).join(".wheel").join("servers.toml"))
}

/// Where the Mac app keeps its own list (`clients/gpui/core/src/servers.rs`): its
/// `WHEEL_GPUI_SERVERS_FILE`, else `~/Library/Application Support/wheel-gpui/servers.json`.
pub fn app_path() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("WHEEL_GPUI_SERVERS_FILE").filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    Ok(Path::new(&home).join("Library/Application Support/wheel-gpui/servers.json"))
}

/// The Mac app's list; empty when the file does not exist.
pub fn app_load(path: &Path) -> Result<Vec<Server>, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("read {}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("read {}: {e}", path.display())),
    }
}

/// Write the Mac app's list whole, through a temporary file and a rename; the running app sees
/// the change and connects or drops at once.
pub fn app_save(path: &Path, servers: &[Server]) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(servers).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("write {}: {e}", path.display()))
}

/// What the Mac app takes of a server this `wheel` lists: its ssh and tailnet addresses, which
/// need no credential from this `wheel` (the app opens its own ssh, and enrolls itself on a
/// tailnet node). None when it has neither.
pub fn for_app(server: &Server) -> Option<Server> {
    let addresses: Vec<Address> = server
        .addresses
        .iter()
        .filter(|a| matches!(a.route, Route::Ssh | Route::Tailnet))
        .map(|a| Address { device: String::new(), ..a.clone() })
        .collect();
    let answered = server.answered.clone().filter(|url| addresses.iter().any(|a| &a.url == url));
    (!addresses.is_empty()).then(|| Server { id: server.id.clone(), label: server.label.clone(), addresses, answered, enabled: true })
}

/// The list; empty when the file does not exist.
pub fn load(path: &Path) -> Result<Vec<Server>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str::<ListFile>(&text)
            .map(|f| f.servers)
            .map_err(|e| format!("read {}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("read {}: {e}", path.display())),
    }
}

/// Write the list whole, through a temporary file and a rename, so a reader never sees half.
pub fn save(path: &Path, servers: &[Server]) -> Result<(), String> {
    let text = toml::to_string(&ListFile {
        servers: servers.to_vec(),
    })
    .map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("write {}: {e}", path.display()))
}

/// Record that `url` answered for server `id`; nothing is written when it already is the one, or
/// when the list no longer holds that address.
pub fn answered(path: &Path, id: &str, url: &str) -> Result<(), String> {
    let mut list = load(path)?;
    match list.iter_mut().find(|s| s.id == id).is_some_and(|server| server.remember(url)) {
        true => save(path, &list),
        false => Ok(()),
    }
}

/// The server `selector` names: a label first, else an id, so a renamed label never hides one.
pub fn find<'a>(servers: &'a [Server], selector: &str) -> Option<&'a Server> {
    servers
        .iter()
        .find(|s| s.label == selector)
        .or_else(|| servers.iter().find(|s| s.id == selector))
}

/// Refuse a label that is empty, names the local wheeld, or would name another server: taken by
/// its label or equal to its id. `own` is the id of the server taking the label.
pub fn check_label(servers: &[Server], label: &str, own: &str) -> Result<(), String> {
    if label.is_empty() || label.chars().any(char::is_whitespace) {
        return Err(format!("a server label has no spaces and is not empty: {label:?}"));
    }
    if label == LOCAL {
        return Err(format!("`{LOCAL}` always names this machine's wheeld"));
    }
    match servers
        .iter()
        .find(|s| s.id != own && (s.label == label || s.id == label))
    {
        Some(other) => Err(format!(
            "`{label}` already names server {} ({}); pick another with --label",
            other.label, other.id
        )),
        None => Ok(()),
    }
}

/// Refuse a server id that is not a UUID's letters: the id names a Keychain item and, off macOS,
/// a file, so one a server chose to escape that folder must never be used.
pub fn check_id(id: &str) -> Result<(), String> {
    match !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        true => Ok(()),
        false => Err(format!("the server reported an id that is not a UUID: {id:?}")),
    }
}

/// A label made from a server's name: lowercase, every run of other characters one `-`.
pub fn label_of(name: &str) -> String {
    let mut label = String::new();
    for c in name.chars() {
        match c.is_ascii_alphanumeric() {
            true => label.push(c.to_ascii_lowercase()),
            false if !label.is_empty() && !label.ends_with('-') => label.push('-'),
            false => {}
        }
    }
    label.trim_end_matches('-').to_string()
}

/// The Keychain service each credential is kept under, its account the server's id.
#[cfg(target_os = "macos")]
const SERVICE: &str = "Wheel Server";

/// Where credentials are kept.
#[derive(Debug, PartialEq)]
enum Store {
    #[cfg(target_os = "macos")]
    Keychain,
    /// One `0600` file per server id in this folder, `credentials/` beside the list.
    Files(PathBuf),
}

/// The Keychain only on macOS under the account's own HOME (`is_account_home`).
fn store(list: &Path, home: Option<&Path>, account_home: Option<&Path>) -> Store {
    #[cfg(target_os = "macos")]
    if is_account_home(home, account_home) {
        return Store::Keychain;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (home, account_home);
    Store::Files(list.parent().unwrap_or(Path::new(".")).join("credentials"))
}

fn current_store(list: &Path) -> Store {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    store(list, home.as_deref(), account_home().as_deref())
}

/// Keep `credential` for server `id`.
pub fn credential_set(list: &Path, id: &str, credential: &str) -> Result<(), String> {
    match current_store(list) {
        #[cfg(target_os = "macos")]
        Store::Keychain => security_framework::passwords::set_generic_password(SERVICE, id, credential.as_bytes())
            .map_err(|e| format!("keep the credential in the Keychain: {e}")),
        Store::Files(dir) => file_set(&dir, id, credential),
    }
}

/// The credential kept for server `id`.
pub fn credential_get(list: &Path, id: &str) -> Result<String, String> {
    match current_store(list) {
        #[cfg(target_os = "macos")]
        Store::Keychain => security_framework::passwords::get_generic_password(SERVICE, id)
            .map_err(|e| format!("read the credential for {id} from the Keychain: {e}"))
            .and_then(|b| String::from_utf8(b).map_err(|e| e.to_string())),
        Store::Files(dir) => file_get(&dir, id),
    }
}

/// Forget the credential for server `id`; one already gone is no error.
pub fn credential_delete(list: &Path, id: &str) -> Result<(), String> {
    match current_store(list) {
        #[cfg(target_os = "macos")]
        Store::Keychain => match security_framework::passwords::delete_generic_password(SERVICE, id) {
            Ok(()) => Ok(()),
            // errSecItemNotFound
            Err(e) if e.code() == -25300 => Ok(()),
            Err(e) => Err(format!("remove the credential for {id} from the Keychain: {e}")),
        },
        Store::Files(dir) => file_delete(&dir, id),
    }
}

fn file_set(dir: &Path, id: &str, credential: &str) -> Result<(), String> {
    use std::io::Write as _;
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
    check_id(id)?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| format!("create {}: {e}", dir.display()))?;
    let path = dir.join(id);
    let _ = std::fs::remove_file(&path);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .and_then(|mut f| f.write_all(credential.as_bytes()))
        .map_err(|e| format!("write {}: {e}", path.display()))
}

fn file_get(dir: &Path, id: &str) -> Result<String, String> {
    check_id(id)?;
    let path = dir.join(id);
    std::fs::read_to_string(&path)
        .map(|c| c.trim().to_string())
        .map_err(|e| format!("read {}: {e}", path.display()))
}

fn file_delete(dir: &Path, id: &str) -> Result<(), String> {
    check_id(id)?;
    let path = dir.join(id);
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("remove {}: {e}", path.display())),
        _ => Ok(()),
    }
}

/// Whether `selector` names this machine's wheeld: `local`, or the id in `$WHEEL_SERVER_ID` that
/// wheeld puts in every pane's environment, which is the id a pane reference carries.
pub fn is_local(selector: &str) -> bool {
    selector == LOCAL || std::env::var("WHEEL_SERVER_ID").is_ok_and(|id| !id.is_empty() && id == selector)
}

/// The value `--server` was given on the command line, read before clap parses so a remote
/// server's command never takes a default from this machine's `WHEEL_PANE` or `WHEEL_SPACE`.
pub fn selector_in(args: &[String]) -> Option<String> {
    let mut args = args.iter().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--" {
            return None;
        }
        if arg == "--server" {
            return args.next().cloned();
        }
        if let Some(value) = arg.strip_prefix("--server=") {
            return Some(value.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_is_the_word_or_this_wheelds_own_id_and_never_an_empty_one() {
        assert!(is_local(LOCAL));
        std::env::set_var("WHEEL_SERVER_ID", "abc");
        assert!(is_local("abc") && !is_local("abd"));
        std::env::set_var("WHEEL_SERVER_ID", "");
        assert!(!is_local(""));
        std::env::remove_var("WHEEL_SERVER_ID");
    }

    #[test]
    fn the_app_takes_only_ssh_and_tailnet_addresses_without_a_device() {
        let addr = |route, url: &str, device: &str| Address { route, url: url.into(), fingerprint: String::new(), device: device.into() };
        let held = Server {
            id: "id1".into(),
            label: "dev".into(),
            addresses: vec![
                addr(Route::Https, "wss://10.0.0.2:7430/ws", "d1"),
                addr(Route::Ssh, "ssh://me@dev", ""),
                addr(Route::Tailnet, "https://wheel-dev.t.ts.net", "d4"),
            ],
            answered: Some("wss://10.0.0.2:7430/ws".into()),
            enabled: false,
        };
        let app = for_app(&held).unwrap();
        assert_eq!(app.addresses.iter().map(|a| (a.url.as_str(), a.device.as_str())).collect::<Vec<_>>(), [("ssh://me@dev", ""), ("https://wheel-dev.t.ts.net", "")]);
        assert_eq!(app.answered, None, "the https address that answered is not the app's");
        assert!(app.enabled);
        let only_https = Server { addresses: held.addresses[..1].to_vec(), ..held };
        assert!(for_app(&only_https).is_none());
    }

    fn server(label: &str, id: &str) -> Server {
        Server {
            label: label.into(),
            id: id.into(),
            addresses: vec![
                Address {
                    route: Route::Https,
                    url: "wss://100.64.0.1:7421/ws".into(),
                    fingerprint: "ab".repeat(32),
                    device: "d1".into(),
                },
                Address {
                    route: Route::Ssh,
                    url: "ssh://me@box".into(),
                    fingerprint: String::new(),
                    device: String::new(),
                },
            ],
            answered: Some("wss://100.64.0.1:7421/ws".into()),
            enabled: true,
        }
    }

    #[test]
    fn a_label_wins_over_an_id_and_an_id_still_finds_a_renamed_server() {
        let list = vec![server("dev", "id-1"), server("id-1", "id-2")];
        assert_eq!(find(&list, "dev").unwrap().id, "id-1");
        assert_eq!(find(&list, "id-1").unwrap().id, "id-2");
        assert_eq!(find(&list, "id-2").unwrap().label, "id-1");
        assert!(find(&list, "nope").is_none());
    }

    #[test]
    fn labels_are_unique_and_never_local() {
        let list = vec![server("dev", "id-1")];
        assert!(check_label(&list, "dev", "id-2").is_err());
        assert!(check_label(&list, "id-1", "id-2").is_err());
        assert!(check_label(&list, "dev", "id-1").is_ok());
        assert!(check_label(&list, LOCAL, "id-2").is_err());
        assert!(check_label(&list, "", "id-2").is_err());
        assert!(check_label(&list, "a b", "id-2").is_err());
        assert!(check_label(&list, "box", "id-2").is_ok());
    }

    #[test]
    fn an_id_that_could_name_another_file_is_refused() {
        assert!(check_id("3c1d0c44-beb9-48ea-a461-7a519aa064cd").is_ok());
        assert!(check_id("../../.profile").is_err());
        assert!(check_id("/etc/passwd").is_err());
        assert!(check_id("").is_err());
    }

    #[test]
    fn a_scratch_home_keeps_credentials_in_a_file_and_never_the_keychain() {
        let dir = tempfile::tempdir().unwrap();
        let (list, own) = (dir.path().join("servers.toml"), Path::new("/Users/me"));
        let files = Store::Files(dir.path().join("credentials"));
        assert_eq!(store(&list, Some(dir.path()), Some(own)), files);
        assert_eq!(store(&list, Some(dir.path()), None), files);
        #[cfg(target_os = "macos")]
        {
            assert_eq!(store(&list, Some(own), Some(own)), Store::Keychain);
            assert_eq!(store(&list, None, Some(own)), Store::Keychain);
        }
        let folder = dir.path().join("credentials");
        file_set(&folder, "ab-1", "secret").unwrap();
        assert_eq!(file_get(&folder, "ab-1").unwrap(), "secret");
        file_delete(&folder, "ab-1").unwrap();
        file_delete(&folder, "ab-1").unwrap();
        assert!(file_get(&folder, "ab-1").is_err());
    }

    #[test]
    fn a_name_becomes_a_label() {
        assert_eq!(label_of("Studio Mac"), "studio-mac");
        assert_eq!(label_of("dev"), "dev");
        assert_eq!(label_of("  Pierce's  MacBook "), "pierce-s-macbook");
    }

    #[test]
    fn the_list_round_trips_and_a_missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("servers.toml");
        assert_eq!(load(&path).unwrap(), vec![]);
        let list = vec![
            server("dev", "id-1"),
            Server { enabled: false, answered: None, ..server("box", "id-2") },
        ];
        save(&path, &list).unwrap();
        assert_eq!(load(&path).unwrap(), list);
        answered(&path, "id-2", "ssh://me@box").unwrap();
        assert_eq!(load(&path).unwrap()[1].answered.as_deref(), Some("ssh://me@box"));
        answered(&path, "id-2", "wss://elsewhere/ws").unwrap();
        assert_eq!(load(&path).unwrap()[1].answered.as_deref(), Some("ssh://me@box"));
    }

    #[test]
    fn the_selector_is_read_before_parsing() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(selector_in(&args(&["wheel", "--server", "dev", "space", "ls"])), Some("dev".into()));
        assert_eq!(selector_in(&args(&["wheel", "space", "ls", "--server=dev"])), Some("dev".into()));
        assert_eq!(selector_in(&args(&["wheel", "space", "ls"])), None);
        assert_eq!(selector_in(&args(&["wheel", "pane", "run", "--", "--server", "x"])), None);
    }
}
