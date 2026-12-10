//! The app's own log, shipped to Loki by the `logship` crate with no wheeld in between, so a
//! window attached to no wheeld, or to one that is down, still leaves a record.
//!
//! Every line goes to a spool file under `~/Library/Logs/<instance>/`; a background thread posts
//! it to the endpoint named by the bundle's `LogShipEndpoint` (written at build time from the
//! build environment) or by `LOGSHIP_ENDPOINT`, and ships nothing when there is none. Nothing a
//! person typed, no prompt and no token goes through here: callers pass op names, ids, counts
//! and durations.
pub use logship::Level;
use logship::{Config, LogShip};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static SHIP: OnceLock<LogShip> = OnceLock::new();

/// What a line is about, as Loki shows it in brackets: `net` for connections and requests,
/// `chat` for transcripts, `ui` for what the window does, `app` for the process.
pub mod area {
    pub const NET: &str = "net";
    pub const CHAT: &str = "chat";
    pub const UI: &str = "ui";
    pub const APP: &str = "app";
}

/// The settings the bundle carries, read from `Contents/Info.plist` of the app this binary is in.
#[derive(Debug, Default, PartialEq)]
pub struct Bundle {
    pub endpoint: Option<String>,
    pub app: Option<String>,
    pub bundle_id: Option<String>,
    pub version: Option<String>,
}

impl Bundle {
    /// None for a bare cargo binary, which has no `Info.plist`.
    pub fn read() -> Option<Self> {
        let exe = std::env::current_exe().ok()?;
        Self::from_plist(&exe.parent()?.parent()?.join("Info.plist"))
    }
    pub fn from_plist(plist: &Path) -> Option<Self> {
        let out = std::process::Command::new("/usr/bin/plutil").args(["-convert", "json", "-o", "-"]).arg(plist).output().ok()?;
        let json: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
        let text = |k: &str| json.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned);
        Some(Self { endpoint: text("LogShipEndpoint"), app: text("LogShipApp"), bundle_id: text("CFBundleIdentifier"), version: text("CFBundleShortVersionString").or_else(|| text("CFBundleVersion")) })
    }
}

/// The settings a run ships with: the bundle's, with the environment's `LOGSHIP_ENDPOINT`,
/// `LOGSHIP_APP` and `LOGSHIP_DEVICE` taking precedence, so a check can point a bare binary at a
/// scratch label.
pub fn config(bundle: Option<&Bundle>, dir: PathBuf) -> Config {
    let dev = bundle.and_then(|b| b.bundle_id.as_deref()).is_some_and(|id| id.ends_with(".dev"));
    let env = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    let app = env("LOGSHIP_APP").or_else(|| bundle.and_then(|b| b.app.clone())).unwrap_or_else(|| if dev { "wheel-mac-dev" } else { "wheel-mac" }.to_owned());
    let build = bundle.and_then(|b| b.version.clone()).unwrap_or_else(|| "unbundled".to_owned());
    let mut config = Config::from_env(&app, &build, dir);
    if config.endpoint.is_empty() {
        config.endpoint = bundle.and_then(|b| b.endpoint.clone()).unwrap_or_default();
    }
    if config.device.is_none() {
        config.device = hostname();
    }
    config
}

fn hostname() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: gethostname writes at most buf.len() bytes into the buffer it is given.
    if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0)?;
    let name = String::from_utf8_lossy(&buf[..end]).trim_end_matches(".local").to_owned();
    (!name.is_empty()).then_some(name)
}

/// `~/Library/Logs/<instance>/logship`: `wheel` for the installed app, `wheel-dev` for the dev one.
pub fn default_dir(bundle: Option<&Bundle>) -> PathBuf {
    let dev = bundle.and_then(|b| b.bundle_id.as_deref()).is_some_and(|id| id.ends_with(".dev"));
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join("Library/Logs").join(if dev { "wheel-dev" } else { "wheel" }).join("mac-app")
}

/// Start the shipper once; every later call is ignored. A failure to open the spool is returned
/// and leaves the log off.
pub fn init() -> std::io::Result<()> {
    let bundle = Bundle::read();
    let dir = std::env::var_os("WHEEL_APPLOG_DIR").map(PathBuf::from).unwrap_or_else(|| default_dir(bundle.as_ref()));
    let ship = LogShip::start(config(bundle.as_ref(), dir))?;
    let _ = SHIP.set(ship);
    Ok(())
}

pub fn log(level: Level, area: &str, msg: &str) {
    if let Some(ship) = SHIP.get() {
        ship.log(level, area, &redact(msg));
    }
}

/// `msg` with every URL and every double-quoted span replaced: an address can carry a token in its
/// query, and a quoted span in an error is usually a name or text the person typed.
pub fn redact(msg: &str) -> String {
    static URL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static QUOTED: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let url = URL.get_or_init(|| regex::Regex::new(r#"[A-Za-z][A-Za-z0-9+.-]*://[^\s"'<>]+"#).expect("a URL pattern"));
    let quoted = QUOTED.get_or_init(|| regex::Regex::new(r#""[^"]*""#).expect("a quoted-span pattern"));
    quoted.replace_all(&url.replace_all(msg, "<url>"), "\"…\"").into_owned()
}
pub fn info(area: &str, msg: &str) {
    log(Level::Info, area, msg);
}
pub fn warn(area: &str, msg: &str) {
    log(Level::Warning, area, msg);
}
pub fn error(area: &str, msg: &str) {
    log(Level::Error, area, msg);
}

/// Deliver what is queued before the process ends, and say how shipping stands.
pub fn flush() -> Option<logship::Status> {
    SHIP.get().map(LogShip::flush)
}

/// Print a line to stderr as the app always has, and put it in the app log too.
#[macro_export]
macro_rules! say {
    ($area:expr, $($arg:tt)*) => {{
        let line = format!($($arg)*);
        eprintln!("wheel-gpui: {line}");
        $crate::applog::info($area, &line);
    }};
}

/// Log a panic, with where it happened, then run the hook that was there.
pub fn log_panics() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        // The message is left out: a panic often prints the value it choked on, which can be typed text.
        error(area::APP, &format!("panic at {place}"));
        flush();
        previous(info);
    }));
}

/// An op's request as one line: what was asked, of which pane, with how it ended.
pub fn request_line(server: &str, op: &str, pane: Option<&str>, outcome: &str, ms: u128) -> String {
    format!("request server={server} op={op} pane={} {outcome} ms={ms}", pane.unwrap_or("-"))
}

/// The op and pane a client frame names, and its `req`; never any other field, so typed text
/// and prompts stay out of the log.
pub fn frame_summary(text: &str) -> Option<(String, Option<String>, Option<u64>)> {
    let json: serde_json::Value = serde_json::from_str(text).ok()?;
    let op = json.get("op")?.as_str()?.to_owned();
    let pane = ["pane", "term", "agent", "space"].iter().find_map(|k| json.get(*k).and_then(|v| v.as_str())).map(str::to_owned);
    Some((op, pane, json.get("req").and_then(|v| v.as_u64())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_summary_names_the_op_and_pane_and_nothing_typed() {
        let (op, pane, req) = frame_summary(r#"{"op":"agent_send","req":7,"agent":"claude-1","text":"my secret prompt"}"#).unwrap();
        assert_eq!((op.as_str(), pane.as_deref(), req), ("agent_send", Some("claude-1"), Some(7)));
        assert!(!request_line("local", &op, pane.as_deref(), "ok", 12).contains("secret"));
    }

    #[test]
    fn a_url_and_a_quoted_name_never_reach_the_log() {
        let out = redact(r#"link https://host.example/x?token=abc failed: space name "Acme Client X" is taken"#);
        assert_eq!(out, r#"link <url> failed: space name "…" is taken"#);
    }

    #[test]
    fn the_bundles_info_plist_names_the_endpoint_and_a_missing_key_ships_nothing() {
        let dir = std::env::temp_dir().join(format!("applog-plist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let plist = |body: &str| format!(r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>{body}<key>CFBundleIdentifier</key><string>com.example.dev</string></dict></plist>"#);
        std::fs::write(dir.join("with.plist"), plist("<key>LogShipEndpoint</key><string>https://loki.invalid/push</string>")).unwrap();
        std::fs::write(dir.join("without.plist"), plist("")).unwrap();
        let with = Bundle::from_plist(&dir.join("with.plist")).unwrap();
        assert_eq!(with.endpoint.as_deref(), Some("https://loki.invalid/push"));
        assert_eq!(Bundle::from_plist(&dir.join("without.plist")).unwrap().endpoint, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_environment_names_the_app_and_a_bare_binary_ships_nothing_by_default() {
        let config = config(None, PathBuf::from("/nonexistent"));
        assert_eq!(config.endpoint, std::env::var("LOGSHIP_ENDPOINT").unwrap_or_default());
        let dev = Bundle { bundle_id: Some("com.piercemakes.wheel.dev".into()), ..Bundle::default() };
        if std::env::var_os("LOGSHIP_APP").is_none() {
            assert_eq!(super::config(Some(&dev), PathBuf::from("/nonexistent")).app, "wheel-mac-dev");
        }
    }
}
