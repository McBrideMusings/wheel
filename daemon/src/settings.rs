//! Wheel's own settings: one table of keys, resolved per project over machine-wide.
//!
//! Two files hold them — `wheel.toml` at the root of a space's directory, and `wheel.toml` in the
//! instance directory beside the token and the saved layout — and a key set in the project's file
//! wins over the machine's, key by key, with a built-in default behind both. A reader is always
//! told which of the three a value came from, because a homepage that is not the one a person
//! expected is otherwise only diagnosable by opening two files and knowing which one wins.
//!
//! Nothing about settings goes in the saved layout, for the same reason nothing about an artifact
//! does: a daemon that drops unknown top-level keys when it rewrites that file must not be able to
//! lose them. Every read goes to the files themselves, so a value a person changes by hand is in
//! force at the next read rather than at the next restart.
use crate::spaces::SpaceDir;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::resume::Harness;
use wheel_proto::{SettingInfo, SettingOrigin};

use crate::server::AppState;

mod presets;

/// Which daemon on this machine a `wheeld` is, as far as the machine file's shared settings go.
#[derive(Clone, Debug)]
pub struct Instance {
    /// `--instance`: `wheel` for the installed server, `wheel-dev` for the dev build.
    pub name: String,
    /// A daemon run with its own `--support-dir` while reading the real machine file: a check or
    /// a hand-run build. It reads neither the log push URL nor the remote listen address, so it
    /// never ships into the live streams or contends for the real server's port.
    pub throwaway: bool,
}

/// The file holding settings, in a project's directory and in the instance directory alike.
pub(crate) const FILE: &str = "wheel.toml";

/// What a key's value has to look like. A key wheel cannot check is not a key: every value a
/// person can write is refused here or accepted knowingly, so no setting reaches the thing that
/// uses it as something that thing has to re-check.
#[derive(Clone, Copy)]
pub(crate) enum Accepts {
    /// A page a browser pane can open: `http://…`, `https://…`, `file:///…` or `about:blank`.
    Page,
    /// An absolute path to an executable file.
    Executable,
    /// Comma-separated entries of letters, digits, `-`, `_` and `:`, or nothing.
    List,
    /// A program to run, with any arguments of its own. Whether it exists is not checked here:
    /// `status` reports that, so a program that is missing is a reading, not a refused write.
    Command,
    /// The name of an agent: one of the `agent.<name>.command` keys.
    Agent,
    /// An absolute directory path, or nothing for the agent's own default.
    Directory,
    /// An address to listen on, `host:port` with a numeric host, or nothing for off.
    Listen,
    /// An `https://` URL, or an `http://` one on this machine, or nothing for off.
    PushUrl,
    /// A whole number of seconds, at least 1.
    Seconds,
    /// A reverse-DNS app id such as `com.piercemakes.wheel.phone`, or nothing.
    AppId,
    /// Comma-separated folders, each `~`, `~/…` or an absolute path; at least one.
    Roots,
    /// Key bindings as Ghostty writes them, comma separated: [`crate::keybind`].
    Keybind,
    /// A font family name of letters, digits, spaces and `-_.,+&'()`, or nothing for the
    /// terminal's own font.
    Font,
    /// A name for people: at most 80 characters with no control characters, or nothing.
    Name,
    /// `usage.meters` entries: `<agent>:<window>:<meter|full>`, comma separated, or nothing.
    Meters,
    /// `usage.labels` entries: `billing`, `folder`, `email`, comma separated, or nothing.
    Labels,
    /// One of a fixed set of words.
    Choice(&'static [&'static str]),
    /// A whole number between the two bounds, inclusive.
    Int(i64, i64),
    /// A whole number a client draws as a slider, `step` apart, counting `unit`.
    Slider { min: i64, max: i64, step: i64, unit: &'static str },
    /// A number between the two bounds, inclusive.
    Float(f64, f64),
    /// `true` or `false`.
    Bool,
    /// Link patterns, a list of entries: [`crate::link_patterns`]. Stored as JSON, written in a
    /// file as an array of tables.
    Patterns,
    /// Composer snippets, a list of `{label, text}` entries: [`crate::snippets`]. Stored and
    /// written as `Patterns` is.
    Snippets,
    /// One line of text for people: at most 200 characters with no control characters, or nothing.
    Line,
    /// Some of the given words, comma separated, each at most once, in the order the person
    /// wants them; nothing for none.
    Ordered(&'static [&'static str]),
    /// A command line `/bin/sh -c` runs, or nothing.
    Shell,
    /// A model in the agent program's own words.
    Model,
}

impl Accepts {
    /// The value as it will be stored, or why it is refused. Trimmed, because a trailing space in
    /// a TOML string is invisible in every reader and breaks the thing that uses it.
    ///
    /// Every value goes through here, whoever wrote it: a `set` before it is written, and a value
    /// read out of a file before it is reported, so a page a person typed into `wheel.toml` by
    /// hand cannot reach the thing that opens it unchecked.
    pub(crate) fn take(self, value: &str) -> Result<String, String> {
        match self {
            Accepts::Page => page(value),
            Accepts::Executable => executable(value),
            Accepts::List => list(value),
            Accepts::Command => command(value),
            Accepts::Agent => agent(value),
            Accepts::Directory => directory(value),
            Accepts::Listen => listen(value),
            Accepts::PushUrl => push_url(value),
            Accepts::Seconds => seconds(value),
            Accepts::AppId => app_id(value),
            Accepts::Roots => roots(value),
            Accepts::Keybind => crate::keybind::take(value),
            Accepts::Font => font(value),
            Accepts::Name => name(value),
            Accepts::Meters => crate::usage::meters_in(value).map(|_| list_trimmed(value)),
            Accepts::Labels => crate::usage::labels_in(value).map(|l| l.join(",")),
            Accepts::Choice(words) => choice(value, words),
            Accepts::Int(min, max) | Accepts::Slider { min, max, .. } => int(value, min, max),
            Accepts::Float(min, max) => float(value, min, max),
            Accepts::Bool => boolean(value),
            Accepts::Patterns => crate::link_patterns::take(value),
            Accepts::Snippets => crate::snippets::take(value),
            Accepts::Line => line(value),
            Accepts::Ordered(words) => ordered(value, words),
            Accepts::Shell => Ok(value.trim().to_string()),
            Accepts::Model => model(value),
        }
    }

    /// The kind of control a client draws for the key.
    fn kind(self) -> wheel_proto::SettingKind {
        use wheel_proto::SettingKind;
        match self {
            Accepts::Choice(_) | Accepts::Model => SettingKind::Choice,
            Accepts::Int(..) | Accepts::Slider { .. } => SettingKind::Int,
            Accepts::Float(..) => SettingKind::Float,
            Accepts::Bool => SettingKind::Bool,
            Accepts::Ordered(_) => SettingKind::Ordered,
            _ => SettingKind::Text,
        }
    }

    /// The words a `Choice` takes, in the order a client lists them; none for any other kind.
    fn choices(self) -> Vec<String> {
        match self {
            Accepts::Choice(words) | Accepts::Ordered(words) => {
                words.iter().map(|w| w.to_string()).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The bounds of a numeric kind.
    fn bounds(self) -> Option<(f64, f64)> {
        match self {
            Accepts::Int(min, max) | Accepts::Slider { min, max, .. } => Some((min as f64, max as f64)),
            Accepts::Float(min, max) => Some((min, max)),
            _ => None,
        }
    }

    /// A slider's step and the unit its number counts.
    fn slider(self) -> Option<(f64, &'static str)> {
        match self {
            Accepts::Slider { step, unit, .. } => Some((step as f64, unit)),
            _ => None,
        }
    }

    /// The value as a TOML file holds it: a number or a boolean for the kinds that are one, so a
    /// file a person reads shows `size = 17` and not `size = "17"`; a string for the rest.
    fn toml(self, value: &str) -> toml_edit::Value {
        match self {
            Accepts::Int(..) | Accepts::Slider { .. } => value
                .parse::<i64>()
                .map(Into::into)
                .unwrap_or_else(|_| value.into()),
            Accepts::Float(..) => value
                .parse::<f64>()
                .map(Into::into)
                .unwrap_or_else(|_| value.into()),
            Accepts::Bool => value
                .parse::<bool>()
                .map(Into::into)
                .unwrap_or_else(|_| value.into()),
            Accepts::Patterns | Accepts::Snippets => crate::link_patterns::to_toml(value),
            // A choice of widths, such as 560, is a number in the file.
            Accepts::Choice(_) => value
                .parse::<i64>()
                .map(Into::into)
                .unwrap_or_else(|_| value.into()),
            _ => value.into(),
        }
    }
}

fn model(value: &str) -> Result<String, String> {
    let value = value.trim();
    let fits = |c: char| c.is_ascii_alphanumeric() || "-_.:/[]".contains(c);
    if value.is_empty() || value.len() > 100 || !value.chars().all(fits) {
        return Err(format!("{value:?} is not a model name"));
    }
    Ok(value.to_string())
}

pub(crate) const CLAUDE_VOICE_MODEL_KEY: &str = "agent.claude.voice_model";
pub(crate) const CODEX_VOICE_MODEL_KEY: &str = "agent.codex.voice_model";

fn voice_model_key(harness: Harness) -> Option<&'static str> {
    match harness {
        Harness::Claude => Some(CLAUDE_VOICE_MODEL_KEY),
        Harness::Codex => Some(CODEX_VOICE_MODEL_KEY),
        Harness::Pi => None,
    }
}

/// A model picker's values and names: the default, the models the program last listed, and the
/// one set, each once.
fn model_choices(default: &str, set: &str, listed: &[wheel_proto::ConfigChoice]) -> (Vec<String>, Vec<String>) {
    let name = |value: &str| listed.iter().find(|c| c.value == value).map_or_else(|| value.to_string(), |c| c.name.clone());
    let mut values: Vec<String> = vec![default.to_string()];
    // "default" is the program's own pick, which the voice agent never takes.
    for value in listed.iter().map(|c| c.value.as_str()).filter(|v| *v != "default").chain([set]) {
        if !values.iter().any(|v| v == value) {
            values.push(value.to_string());
        }
    }
    let names = values.iter().map(|v| name(v)).collect();
    (values, names)
}

/// Some of `words` in the order given, each once.
fn ordered(value: &str, words: &[&str]) -> Result<String, String> {
    let mut seen: Vec<&str> = Vec::new();
    for entry in value.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let Some(word) = words.iter().find(|w| **w == entry) else {
            return Err(format!("{entry:?} is not one of {}", words.join(", ")));
        };
        if seen.contains(word) {
            return Err(format!("{entry:?} is listed twice"));
        }
        seen.push(word);
    }
    Ok(seen.join(","))
}

/// One of `words`.
fn choice(value: &str, words: &[&str]) -> Result<String, String> {
    let value = value.trim();
    match words.contains(&value) {
        true => Ok(value.to_string()),
        false => Err(format!("{value:?} is not one of {}", words.join(", "))),
    }
}

/// A whole number from `min` to `max`.
fn int(value: &str, min: i64, max: i64) -> Result<String, String> {
    let value = value.trim();
    match value.parse::<i64>() {
        Ok(n) if (min..=max).contains(&n) => Ok(n.to_string()),
        _ => Err(format!(
            "{value:?} is not a whole number from {min} to {max}"
        )),
    }
}

/// A number from `min` to `max`.
fn float(value: &str, min: f64, max: f64) -> Result<String, String> {
    let value = value.trim();
    match value.parse::<f64>() {
        Ok(n) if n.is_finite() && (min..=max).contains(&n) => Ok(n.to_string()),
        _ => Err(format!("{value:?} is not a number from {min} to {max}")),
    }
}

/// `true` or `false`.
fn boolean(value: &str) -> Result<String, String> {
    match value.trim() {
        v @ ("true" | "false") => Ok(v.to_string()),
        other => Err(format!("{other:?} is not true or false")),
    }
}

/// What a browser pane may point at, and what the `browser.homepage` setting may hold: one rule,
/// [`wheel_proto::page_allowed`], which the saved layout is read against as well, so a pane, a
/// setting and a file cannot disagree about what a page is.
pub(crate) fn page(value: &str) -> Result<String, String> {
    let value = value.trim();
    match wheel_proto::page_allowed(value) {
        true => Ok(value.to_string()),
        false => Err(format!(
            "{value:?} is not a page a pane can open: give an http:// or https:// URL with a host, a file:/// URL, or about:blank"
        )),
    }
}

/// Comma-separated ids, stored without spaces.
fn list(value: &str) -> Result<String, String> {
    let entries: Vec<&str> = value
        .split(',')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .collect();
    match entries.iter().find(|e| {
        !e.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
    }) {
        Some(bad) => Err(format!(
            "{bad:?} is not an id: use letters, digits, - _ and :"
        )),
        None => Ok(entries.join(",")),
    }
}

/// A comma list with its entries trimmed and the empty ones dropped.
fn list_trimmed(value: &str) -> String {
    value
        .split(',')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .collect::<Vec<_>>()
        .join(",")
}

/// A font family name, or nothing.
fn font(value: &str) -> Result<String, String> {
    let value = value.trim();
    let plain = |c: char| c.is_alphanumeric() || " -_.,+&'()".contains(c);
    match value.chars().count() <= 80 && value.chars().all(plain) {
        true => Ok(value.to_string()),
        false => Err("a font family is a name of at most 80 characters: letters, digits, spaces and - _ . , + & ' ( )".into()),
    }
}

/// One line of text for people, or nothing.
fn line(value: &str) -> Result<String, String> {
    let value = value.trim();
    match value.chars().count() <= 200 && !value.chars().any(char::is_control) {
        true => Ok(value.to_string()),
        false => Err("a line is at most 200 characters with no control characters".into()),
    }
}

/// A name for people, or nothing.
fn name(value: &str) -> Result<String, String> {
    let value = value.trim();
    match value.chars().count() <= 80 && !value.chars().any(char::is_control) {
        true => Ok(value.to_string()),
        false => Err("a name is at most 80 characters with no control characters".into()),
    }
}

/// A non-empty command line.
fn command(value: &str) -> Result<String, String> {
    let value = value.trim();
    match crate::claude::words(value).is_empty() {
        true => Err("an agent command names a program".into()),
        false => Ok(value.to_string()),
    }
}

/// The names of the agents wheel has, in key order: the middle of every `agent.<name>.command`.
pub(crate) fn agent_names() -> Vec<&'static str> {
    KEYS.iter()
        .filter_map(|k| k.id.strip_prefix("agent.")?.strip_suffix(".command"))
        .collect()
}

/// An absolute path, or empty. Whether it exists is not checked: an agent creates its own home on
/// first start, so a directory that is not there yet is a fresh login, not a refused write.
/// `path` with its folder resolved through symlinks; the file itself need not exist. Unchanged when the
/// folder does not exist either.
fn resolved_path(path: &Path) -> PathBuf {
    match (path.parent().and_then(|d| std::fs::canonicalize(d).ok()), path.file_name()) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => path.to_path_buf(),
    }
}

fn directory(value: &str) -> Result<String, String> {
    let value = value.trim();
    match value.is_empty() || Path::new(value).is_absolute() {
        true => Ok(value.to_string()),
        false => Err(format!("{value:?} is not an absolute path")),
    }
}

/// Folders to browse from, stored without spaces around the commas.
fn roots(value: &str) -> Result<String, String> {
    let entries: Vec<&str> = value
        .split(',')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .collect();
    if entries.is_empty() {
        return Err("give at least one folder, or unset the setting for the default".into());
    }
    match entries
        .iter()
        .find(|e| !(**e == "~" || e.starts_with("~/") || Path::new(e).is_absolute()))
    {
        Some(bad) => Err(format!(
            "{bad:?} is not a folder to browse from: use ~, a path under ~/, or an absolute path"
        )),
        None => Ok(entries.join(",")),
    }
}

/// A socket address like `0.0.0.0:7430`, or empty for no remote listener.
fn listen(value: &str) -> Result<String, String> {
    let value = value.trim();
    match value.is_empty() || value.parse::<std::net::SocketAddr>().is_ok() {
        true => Ok(value.to_string()),
        false => Err(format!(
            "{value:?} is not an address to listen on: give an IP address and a port such as 0.0.0.0:7430, or nothing"
        )),
    }
}

/// Where the daemon pushes its log lines: a Loki push endpoint, or empty for not at all.
fn push_url(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(String::new());
    }
    crate::outbound::check(value, "https", "http")
        .map(|()| value.to_string())
        .map_err(|why| format!("{why}; give a URL such as https://logs.example/loki/api/v1/push, or nothing"))
}

/// A whole number of seconds, at least 1.
fn seconds(value: &str) -> Result<String, String> {
    let value = value.trim();
    match value.parse::<u64>() {
        Ok(n) if n >= 1 => Ok(n.to_string()),
        _ => Err(format!(
            "{value:?} is not a number of seconds: give a whole number, 1 or more"
        )),
    }
}

/// A reverse-DNS app id: dot-separated parts of letters, digits and `-`, or empty.
fn app_id(value: &str) -> Result<String, String> {
    let value = value.trim();
    let ok = value.is_empty()
        || value.split('.').all(|part| {
            !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        });
    match ok {
        true => Ok(value.to_string()),
        false => Err(format!(
            "{value:?} is not an app id: give dot-separated letters, digits and -, such as com.piercemakes.wheel.phone"
        )),
    }
}

fn agent(value: &str) -> Result<String, String> {
    let value = value.trim();
    match agent_names().contains(&value) {
        true => Ok(value.to_string()),
        false => Err(format!(
            "{value:?} is not an agent: wheel's agents are {}",
            agent_names().join(", ")
        )),
    }
}

/// An absolute path to a file with an execute bit set. Checked where it is written and where it is
/// read, so a hand-written path to a missing or non-executable file is the key's problem rather
/// than a terminal that fails to start.
pub(crate) fn executable(value: &str) -> Result<String, String> {
    use std::os::unix::fs::PermissionsExt;
    let value = value.trim();
    if !Path::new(value).is_absolute() {
        return Err(format!("{value:?} is not an absolute path"));
    }
    match std::fs::metadata(value) {
        Err(e) => Err(format!("{value:?} cannot be read: {e}")),
        Ok(m) if !m.is_file() => Err(format!("{value:?} is not a file")),
        Ok(m) if m.permissions().mode() & 0o111 == 0 => Err(format!("{value:?} is not executable")),
        Ok(_) => Ok(value.to_string()),
    }
}

/// One setting wheel has.
struct Key {
    id: &'static str,
    accepts: Accepts,
    default: &'static str,
    help: &'static str,
}

/// The key a browser pane opens when nobody gave it a URL.
pub(crate) const HOMEPAGE: &str = "browser.homepage";

/// The key choosing where a split that names no side puts the new pane.
pub(crate) const PLACEMENT: &str = "panes.placement";

/// The key naming the shell a new terminal pane starts.
pub(crate) const SHELL: &str = "terminal.shell";

/// The key naming the agent a new agent pane runs when nobody named one.
pub(crate) const AGENT_DEFAULT: &str = "agent.default";

/// The key naming the address the remote (TLS) listener binds.
pub(crate) const REMOTE_LISTEN: &str = "remote.listen";

/// The keys turning the tailnet route on and widening who it admits.
pub(crate) const TAILNET_ENABLED: &str = "server.tailnet.enabled";
pub(crate) const TAILNET_ALLOW: &str = "server.tailnet.allow";

/// The key holding the server's name for people; empty means the hostname.
pub(crate) const SERVER_NAME: &str = "server.name";

/// The key holding the system colour of the server's mark; empty means one picked by its id.
pub(crate) const SERVER_COLOR: &str = "server.color";

/// The key holding the icon of the server's mark; empty means the platform's own glyph.
pub(crate) const SERVER_ICON: &str = "server.icon";

/// The key holding the largest file, in MB, this machine takes as an upload.
pub(crate) const UPLOAD_FILE_LIMIT: &str = "uploads.file_limit";

/// The key naming the Loki push endpoint the daemon ships its log lines to.
pub(crate) const LOGS_PUSH_URL: &str = "logs.push_url";

/// The key holding the seconds the log shipper waits after a failed push before its first retry.
pub(crate) const LOGS_RETRY_S: &str = "logs.retry_s";

/// The key listing the status ranks that show a dot.
pub(crate) const STATUS_DOTS: &str = "status.dots";

pub(crate) const PUSH_EVENTS: &str = "push.events";
pub(crate) const PUSH_AFTER_S: &str = "push.after_seconds";
pub(crate) const PUSH_LIVE_ACTIVITY: &str = "push.live_activity";
pub(crate) const PUSH_KEY: &str = "push.apns.key";
pub(crate) const PUSH_KEY_ID: &str = "push.apns.key_id";
pub(crate) const PUSH_TEAM_ID: &str = "push.apns.team_id";
pub(crate) const PUSH_TOPIC: &str = "push.apns.topic";
pub(crate) const PUSH_SERVER: &str = "push.apns.server";

/// The key listing the folders the space browser starts from.
pub(crate) const SPACES_ROOTS: &str = "spaces.roots";

/// The key choosing whether a session closes itself when its last space leaves it.
pub(crate) const SESSIONS_CLOSE_EMPTY: &str = "sessions.close_empty";

/// The key holding the key bindings over the Mac app's own.
pub(crate) const KEYBIND: &str = "keybind";

/// The keys only this machine's file sets: what the usage strip shows, the programs the agents run,
/// whether the daemon listens for remote clients, which status dots show, where its logs go, the
/// app's own font and which keys do what belong to the machine, not to any one space.
fn machine_only(id: &str) -> bool {
    id == KEYBIND
        || id.starts_with("usage.")
        || id.starts_with("agent.")
        || id.starts_with("remote.")
        || id.starts_with("server.")
        || id.starts_with("status.")
        || id.starts_with("logs.")
        || id.starts_with("push.")
        || id.starts_with("spaces.")
        || id.starts_with("sessions.")
        || id.starts_with("interface.")
        || id.starts_with("uploads.")
        || id == "links.schemes"
}

/// Every setting wheel has. A key absent here does not exist: a `get` or a `set` naming one is
/// refused, naming the keys that do exist. A key in a `wheel.toml` that is not one of these is a
/// key wheel never reads, which `wheel config ls` cannot report because it reports settings, not
/// file contents — so a typo in a hand-written file is silent, and finding it is reading the file.
const KEYS: [Key; 96] = [
    Key {
        id: TAILNET_ENABLED,
        accepts: Accepts::Bool,
        default: "false",
        help: "Whether wheeld joins the tailnet as a node of its own and serves clients over https there. It admits the node's owner; `wheel status` shows where it stands and, until it is logged in, the login link. Read from this machine's file only; another instance reads server.<instance>.tailnet.enabled.",
    },
    Key {
        id: TAILNET_ALLOW,
        accepts: Accepts::List,
        default: "",
        help: "Tailnet logins admitted besides the node's owner, comma separated. Read from this machine's file only; another instance reads server.<instance>.tailnet.allow.",
    },
    Key {
        id: HOMEPAGE,
        accepts: Accepts::Page,
        default: "about:blank",
        help: "The page a browser pane opens on when nobody gave it a URL.",
    },
    Key {
        id: "links.open",
        accepts: Accepts::Choice(&["wheel", "os"]),
        default: "wheel",
        help: "Where a link that leaves its view opens: in Wheel (a page from a chat in a browser pane beside it, a file from a chat in a Files pane beside it, a page from an artifact in a browser pane beside it, a new window from a browser pane in that pane), or in the system's default app. Holding `links.modifier` while clicking opens it in the other place.",
    },
    Key {
        id: "links.modifier",
        accepts: Accepts::Choice(&["command", "shift", "option", "control"]),
        default: "command",
        help: "The key that, held while clicking a link, opens it in the other place from `links.open`.",
    },
    Key {
        id: "links.schemes",
        accepts: Accepts::List,
        default: "",
        help: "Schemes a link clicked in a browser pane or a page may open with their app, besides http, https, mailto, tel, sms and facetime, comma separated (`obsidian,vscode`). Any other scheme is refused. Read from this machine's file only.",
    },
    Key {
        id: PLACEMENT,
        accepts: Accepts::Choice(&["dwindle", "main-stack", "grid", "off"]),
        default: "dwindle",
        help: "Where a split that names no side puts the new pane. dwindle: splits the pane along its longer side (right when it is wider than tall, else below); main-stack: the space's first pane keeps the left half and every other pane stacks in one column on the right, newest at the bottom; grid: every pane in the squarest rows of equal sizes, newest last (main-stack and grid rebuild the layout; a placed divider stays only if it still lies between the same two panes); off: always to the right of the pane.",
    },
    Key {
        id: SHELL,
        accepts: Accepts::Executable,
        default: "",
        help: "Absolute path of the shell a new terminal pane starts; empty means the login shell. A shell set here starts as a plain shell, not a login shell.",
    },
    Key {
        id: crate::usage::AGENTS_KEY,
        accepts: Accepts::List,
        default: "claude,codex",
        help: "The coding agents the usage strip and the Usage window show, comma separated (claude, codex). An agent wheel cannot read usage for is listed there as not detected or unreadable. Read from this machine's file only.",
    },
    Key {
        id: crate::usage::METERS_KEY,
        accepts: Accepts::Meters,
        default: crate::usage::METERS_DEFAULT,
        help: "The windows the usage strip draws, comma separated as agent:window:level in strip order, for every login of that agent: the level is meter (bar and percentage) or full (bar, percentage, pace tick and reset time), and a window not listed is off (claude:5h:meter, claude:weekly:full, claude:weekly-fable:meter, codex:weekly:meter). The window ids come from each reading: wheel usage lists them. Read from this machine's file only.",
    },
    Key {
        id: crate::usage::LABELS_KEY,
        accepts: Accepts::Labels,
        default: "folder",
        help: "What the usage strip prints beside each login's bars, comma separated: billing (the plan or billing kind), folder (the login folder, printed only when the agent has two or more logins), email. Read from this machine's file only.",
    },
    Key {
        id: "agent.claude.command",
        accepts: Accepts::Command,
        default: "claude",
        help: "The program an agent pane running Claude Code starts, with any arguments of its own; found on PATH when it has no directory. Read from this machine's file only.",
    },
    Key {
        id: "agent.codex.command",
        accepts: Accepts::Command,
        default: "codex",
        help: "The program an agent pane running Codex starts, with any arguments of its own; found on PATH when it has no directory. Read from this machine's file only.",
    },
    Key {
        id: "agent.pi.command",
        accepts: Accepts::Command,
        default: "pi",
        help: "The program an agent pane running pi starts, with any arguments of its own (a --model, say); found on PATH when it has no directory. Read from this machine's file only.",
    },
    Key {
        id: CLAUDE_VOICE_MODEL_KEY,
        accepts: Accepts::Model,
        default: crate::driver::CLAUDE_VOICE_MODEL,
        help: "The model that speaks for a Claude Code agent in voice mode; its use counts against that login's usage. Read from this machine's file only.",
    },
    Key {
        id: CODEX_VOICE_MODEL_KEY,
        accepts: Accepts::Model,
        default: crate::driver::CODEX_VOICE_MODEL,
        help: "The model that speaks for a Codex agent in voice mode; its use counts against that login's usage. Read from this machine's file only.",
    },
    Key {
        id: "agent.claude.home",
        accepts: Accepts::Directory,
        default: "",
        help: "The directory Claude Code runs with as CLAUDE_CONFIG_DIR, where its login and conversations live; empty means its own default, ~/.claude. A pane that was moved from a terminal keeps the directory it ran with. Read from this machine's file only.",
    },
    Key {
        id: "agent.codex.home",
        accepts: Accepts::Directory,
        default: "",
        help: "The directory Codex runs with as CODEX_HOME, where its login and threads live; empty means its own default, ~/.codex. Read from this machine's file only.",
    },
    Key {
        id: "agent.pi.home",
        accepts: Accepts::Directory,
        default: "",
        help: "The directory pi runs with as PI_CODING_AGENT_DIR, where its settings, logins and sessions live; empty means its own default, ~/.pi/agent. Read from this machine's file only.",
    },
    Key {
        id: AGENT_DEFAULT,
        accepts: Accepts::Agent,
        default: "claude",
        help: "The agent a new agent pane runs when nobody names one (claude, codex, pi). Read from this machine's file only.",
    },
    Key {
        id: REMOTE_LISTEN,
        accepts: Accepts::Listen,
        default: "",
        help: "The address wheeld also listens on for remote clients over TLS with a self-signed certificate, such as 0.0.0.0:7430; empty means no remote access. Read when wheeld starts, from this machine's file only, by the default instance; another instance (the dev build) reads `remote.<instance>.listen` instead, so it never takes this port; `wheel remote info` shows the certificate fingerprint a client pins.",
    },
    Key {
        id: SERVER_NAME,
        accepts: Accepts::Name,
        default: "",
        help: "This server's name as every paired client shows it, at most 80 characters; empty means the hostname. Read from this machine's file only.",
    },
    Key {
        id: SERVER_COLOR,
        accepts: Accepts::Choice(&crate::identity::COLOR_SETTING),
        default: "",
        help: "The macOS system colour of this server's mark in every paired client (red, orange, yellow, green, mint, teal, cyan, blue, indigo, purple, pink, brown, gray); empty picks one from the server's id. Read from this machine's file only.",
    },
    Key {
        id: SERVER_ICON,
        accepts: Accepts::Choice(&crate::identity::ICON_SETTING),
        default: "",
        help: "The icon of this server's mark in every paired client (laptop, rack, desktop, tower, cloud, globe, house, bolt); empty shows the glyph of the server's platform. Read from this machine's file only.",
    },
    Key {
        id: UPLOAD_FILE_LIMIT,
        accepts: Accepts::Slider { min: 25, max: wheel_proto::UPLOAD_LIMIT_MAX_MB as i64, step: 25, unit: "MB" },
        default: "100",
        help: "The largest file a Mac or iPhone can attach to an agent on this machine, 25 to 500 MB. Read from this machine's file only.",
    },
    Key {
        id: STATUS_DOTS,
        accepts: Accepts::List,
        default: "needs_you,stopped,working,done,idle",
        help: "The status ranks that show a dot beside a pane, a space's sidebar row and its tab, comma separated (needs_you, stopped, working, done, idle); empty shows no dots. Read from this machine's file only.",
    },
    Key {
        id: PUSH_EVENTS,
        accepts: Accepts::List,
        default: "needs_you,failed,turn_done",
        help: "The events that send the paired phone a notification, comma separated: needs_you (an agent waits on a permission or a question), failed (an agent stopped and will not run again), turn_done (an agent finished a turn that ran at least push.after_seconds). Empty sends none. Read from this machine's file only.",
    },
    Key {
        id: PUSH_AFTER_S,
        accepts: Accepts::Seconds,
        default: "120",
        help: "The seconds a turn has to run before finishing it sends a turn_done notification. Read from this machine's file only.",
    },
    Key {
        id: PUSH_LIVE_ACTIVITY,
        accepts: Accepts::Bool,
        default: "true",
        help: "Whether the paired phone shows a Live Activity for each session with an agent working or waiting on the person, listing each one's space and state; a permission request opens the Dynamic Island with Deny and Allow. Sent through the push.apns key. Read from this machine's file only.",
    },
    Key {
        id: PUSH_KEY,
        accepts: Accepts::Directory,
        default: "",
        help: "The absolute path of the Apple Push Notification service key (the AuthKey_<id>.p8 file) wheeld signs its requests with; empty means no push. Read from this machine's file only.",
    },
    Key {
        id: PUSH_KEY_ID,
        accepts: Accepts::List,
        default: "",
        help: "The 10-character id of the push key, shown beside it in the Apple developer account. Read from this machine's file only.",
    },
    Key {
        id: PUSH_TEAM_ID,
        accepts: Accepts::List,
        default: "",
        help: "The 10-character id of the Apple developer team that owns the push key. Read from this machine's file only.",
    },
    Key {
        id: PUSH_TOPIC,
        accepts: Accepts::AppId,
        default: "com.piercemakes.wheel.phone",
        help: "The bundle id of the phone app, which Apple's push service takes as the notification's topic. Read from this machine's file only.",
    },
    Key {
        id: PUSH_SERVER,
        accepts: Accepts::PushUrl,
        default: "https://api.push.apple.com",
        help: "The push service wheeld sends to: https://api.push.apple.com for an app installed from the App Store or TestFlight, https://api.sandbox.push.apple.com for a build run from Xcode. Read from this machine's file only.",
    },
    Key {
        id: LOGS_PUSH_URL,
        accepts: Accepts::PushUrl,
        default: "",
        help: "The Loki push endpoint (…/loki/api/v1/push) the daemon ships its log, its usage journal and the apps' log lines to; empty means they stay on this machine. `wheel status` shows whether they are arriving. Read from this machine's file only, by the default instance; another instance (the dev build) reads `logs.<instance>.push_url` instead, so its lines never mix into the installed server's.",
    },
    Key {
        id: LOGS_RETRY_S,
        accepts: Accepts::Seconds,
        default: "5",
        help: "The seconds the log shipper waits after a failed push before it tries again, checked every 5 seconds so a value under 5 waits 5; each further failure doubles the wait, up to 300. A store that sends its own Retry-After overrides it. Read from this machine's file only.",
    },
    Key {
        id: SPACES_ROOTS,
        accepts: Accepts::Roots,
        default: "~",
        help: "The folders the new-space browser starts from, comma separated (~, ~/Projects, /srv/code). Unset, it is ~ plus the parent folder of every recent space. Read from this machine's file only.",
    },
    Key {
        id: SESSIONS_CLOSE_EMPTY,
        accepts: Accepts::Bool,
        default: "true",
        help: "Whether a session closes itself when its last space closes or moves to another session. The last session left never closes. A session made empty stays until a space joins it or someone closes it. Read from this machine's file only.",
    },
    Key {
        id: KEYBIND,
        accepts: Accepts::Keybind,
        default: "",
        help: "Key bindings over Wheel's own, comma separated, written as Ghostty writes them: cmd+shift+d=split-down binds a key, cmd+d=unbind frees one, and clear drops every binding before it. Modifiers are cmd, ctrl, opt and shift; keys are a letter, a digit, f1–f12 or a name (enter, tab, escape, arrow_left, comma, equal, minus, bracket_left). Read from this machine's file only.",
    },
    Key {
        id: "interface.font.family",
        accepts: Accepts::Choice(&["system", "serif", "rounded", "mono"]),
        default: "system",
        help: "The typeface of the app outside chats and terminals: system, serif, rounded or mono. The Mac draws rounded as system. Read from this machine's file only.",
    },
    Key {
        id: "interface.font.size",
        accepts: Accepts::Int(12, 18),
        default: "14",
        help: "The size of the app's own text in points, 12 to 18; chats and terminals have their own. Read from this machine's file only.",
    },
    Key {
        id: "terminal.font.family",
        accepts: Accepts::Font,
        default: "",
        help: "The typeface of terminal panes, by family name such as Menlo or JetBrains Mono; empty uses the terminal's own font.",
    },
    Key {
        id: "terminal.font.size",
        accepts: Accepts::Int(8, 36),
        default: "14",
        help: "The size of terminal text in points, 8 to 36.",
    },
    Key {
        id: "terminal.line_height",
        accepts: Accepts::Float(0.8, 2.0),
        default: "1.0",
        help: "The height of a terminal row as a multiple of the font's own row height, 0.8 to 2.0.",
    },
    Key {
        id: "terminal.theme",
        accepts: Accepts::Choice(&["default", "solarized", "gruvbox", "github"]),
        default: "default",
        help: "The colours of terminal panes: default, solarized, gruvbox or github. Each has a light and a dark palette that follow the appearance.",
    },
    Key {
        id: "terminal.cursor.style",
        accepts: Accepts::Choice(&["block", "bar", "underline"]),
        default: "block",
        help: "The shape of the terminal cursor: block, bar or underline.",
    },
    Key {
        id: "terminal.cursor.blink",
        accepts: Accepts::Bool,
        default: "true",
        help: "Whether the terminal cursor blinks.",
    },
    Key {
        id: "chat.font.family",
        accepts: Accepts::Choice(&["system", "serif", "rounded", "mono"]),
        default: "system",
        help: "The typeface of the chat transcript: system, serif, rounded or mono.",
    },
    Key {
        id: "chat.font.size",
        accepts: Accepts::Int(10, 22),
        default: "14",
        help: "The size of chat text in points, 10 to 22. Tool lines and times follow it, a step or two smaller.",
    },
    Key {
        id: "chat.line_height",
        accepts: Accepts::Float(1.1, 2.0),
        default: "1.625",
        help: "The height of a line of chat text as a multiple of its size, 1.1 to 2.0.",
    },
    Key {
        id: "chat.paragraph_spacing",
        accepts: Accepts::Int(0, 24),
        default: "14",
        help: "The space between paragraphs and blocks of a reply, in points, 0 to 24.",
    },
    Key {
        id: "chat.bold.weight",
        accepts: Accepts::Choice(&["600", "700"]),
        default: "700",
        help: "How heavy bold text, headings and table headers are: 600 is semibold, 700 is bold.",
    },
    Key {
        id: "chat.bold.color",
        accepts: Accepts::Choice(&["strong", "accent"]),
        default: "strong",
        help: "The colour of bold text, headings and table headers: the strongest text colour, or the accent colour.",
    },
    Key {
        id: "chat.text.color",
        accepts: Accepts::Choice(&["muted", "strong"]),
        default: "muted",
        help: "The colour of a reply's body text: muted so that bold stands out, or as strong as the bold.",
    },
    Key {
        id: "chat.limit_width",
        accepts: Accepts::Bool,
        default: "false",
        help: "Keep a conversation in a centred column at most 736 points wide; off uses the whole pane.",
    },
    Key {
        id: "chat.message.style",
        accepts: Accepts::Choice(&["wash", "bubble", "accent", "plain"]),
        default: "wash",
        help: "How your messages are drawn: wash (a dark wash of the accent colour), bubble (grey), accent (the full accent colour) or plain.",
    },
    Key {
        id: "chat.message.align",
        accepts: Accepts::Choice(&["right", "left"]),
        default: "right",
        help: "Which side your messages sit on: right or left.",
    },
    Key {
        id: "chat.density",
        accepts: Accepts::Choice(&["compact", "comfortable", "spacious"]),
        default: "comfortable",
        help: "The space between turns and between the parts of a turn: compact, comfortable or spacious.",
    },
    Key {
        id: "chat.quote.style",
        accepts: Accepts::Choice(&["bar", "fill", "italic"]),
        default: "bar",
        help: "How a block quote is drawn: bar, fill or italic.",
    },
    Key {
        id: "chat.list.spacing",
        accepts: Accepts::Int(0, 12),
        default: "0",
        help: "The space between the items of a list, in points, 0 to 12.",
    },
    Key {
        id: "chat.list.bullet",
        accepts: Accepts::Choice(&["inset", "hanging"]),
        default: "inset",
        help: "Where a list's bullet sits: inset (just inside the text's edge) or hanging (right against the item's text).",
    },
    Key {
        id: "chat.timestamps",
        accepts: Accepts::Bool,
        default: "false",
        help: "Show the time under each message.",
    },
    Key {
        id: "chat.tools.summary",
        accepts: Accepts::Choice(&["each", "runs", "turn"]),
        default: "turn",
        help: "How tool calls are summarised: each call, each run of calls, or one line per turn.",
    },
    Key {
        id: "chat.work.summary",
        accepts: Accepts::Choice(&["time", "counts", "both"]),
        default: "time",
        help: "What a finished work line says: time (\"Worked for 1m 23s\"), counts (\"Ran 2 commands, read 3 files\") or both.",
    },
    Key {
        id: "chat.thinking",
        accepts: Accepts::Choice(&["live", "collapsed", "hidden"]),
        default: "collapsed",
        help: "How the agent's reasoning shows: live while it streams, collapsed, or hidden.",
    },
    Key {
        id: "chat.suggestions",
        accepts: Accepts::Bool,
        default: "true",
        help: "Draw the suggested replies an agent ends a reply with (a ```suggestions block) as chips above the composer; a tap sends one. Off hides the chips and the block.",
    },
    Key {
        id: "chat.edits.card",
        accepts: Accepts::Bool,
        default: "true",
        help: "Show a card of the files a turn edited.",
    },
    Key {
        id: "chat.edits.shown",
        accepts: Accepts::Int(1, 50),
        default: "3",
        help: "How many files the edits card lists before folding the rest behind a \"… more files\" row, 1 to 50.",
    },
    Key {
        id: "chat.links.files",
        accepts: Accepts::Choice(&["pane", "off"]),
        default: "pane",
        help: "What a file path in a reply does when clicked: open it in a pane beside the chat, or nothing (the path stays plain text).",
    },
    Key {
        id: "chat.links.file_label",
        accepts: Accepts::Choice(&["name", "full"]),
        default: "name",
        help: "Show a file link as its name or its full path.",
    },
    Key {
        id: "chat.links.underline",
        accepts: Accepts::Bool,
        default: "true",
        help: "Underline the links in a reply.",
    },
    Key {
        id: "chat.links.color",
        accepts: Accepts::Choice(&["link", "text", "accent"]),
        default: "text",
        help: "The colour of a web link in a reply: the system link colour, the reply's text colour, or the accent colour. A link colour is darkened or lightened until it reads at 4.5 to 1 against the chat ground.",
    },
    Key {
        id: "chat.links.patterns",
        accepts: Accepts::Patterns,
        default: r#"[{"match":"\\b[psw]\\d+\\b","action":"lookup"}]"#,
        help: "How a reply's text becomes links and styles: a list of entries, each a regular expression `match` and an `action` of open (a `url`), run (a `command`, in a new terminal pane beside the chat), copy, lookup (the match is a pane, space or agent id, linked when it exists) or style (a `style` of bold, italic, code, strike and a #rrggbb colour); $0, $1… stand for the match and its groups. The default links pane, space and agent ids; a list you set replaces it.",
    },
    Key {
        id: "chat.composer.placeholder",
        accepts: Accepts::Line,
        default: "",
        help: "The grey text an agent's empty composer shows; nothing for none.",
    },
    Key {
        id: "chat.composer.hint",
        accepts: Accepts::Line,
        default: "",
        help: "A line above an agent's composer; nothing for no line.",
    },
    Key {
        id: "chat.snippets",
        accepts: Accepts::Snippets,
        default: "[]",
        help: "Buttons above an agent's composer: a list of entries, each a `label` and the `text` a click inserts at the cursor, sending nothing.",
    },
    Key {
        id: "chat.images.inline",
        accepts: Accepts::Bool,
        default: "true",
        help: "Show an image in a reply in the transcript.",
    },
    Key {
        id: "chat.images.max_height",
        accepts: Accepts::Int(60, 600),
        default: "220",
        help: "The tallest an inline image may be, in points, 60 to 600.",
    },
    Key {
        id: "chat.footer.items",
        accepts: Accepts::Ordered(&[
            "context",
            "background",
            "directory",
            "branch",
            "changes",
            "profile",
            "billing",
        ]),
        default: "context,background,directory,branch,changes,profile,billing",
        help: "What the line under an agent's composer shows, left to right: context, background (running tasks), directory, branch, changes, profile (the login the agent runs under, shown only while its agent has two or more logins) and billing (what pays for that login; for pi, the model's provider). Git items show only where the directory is a repository. The agent's model, effort and permission controls stay at the right.",
    },
    Key {
        id: "chat.footer.artifact",
        accepts: Accepts::List,
        default: "",
        help: "A plugin pane, as <plugin>:<pane>, that fills the line under an agent's composer in place of chat.footer.items; empty draws the items. chat.footer.command, when set, replaces either.",
    },
    Key {
        id: "chat.footer.command",
        accepts: Accepts::Shell,
        default: "",
        help: "A command whose printed lines, ANSI colours kept, fill the line under an agent's composer in place of chat.footer.items. It runs through /bin/sh -c in the pane's directory, with a JSON context on stdin, when the pane's context, state or directory changes and every chat.footer.every seconds.",
    },
    Key {
        id: "chat.footer.every",
        accepts: Accepts::Int(0, 86400),
        default: "0",
        help: "How often, in seconds, chat.footer.command runs again; 0 runs it only when the pane changes.",
    },
    Key {
        id: "chat.footer.lines",
        accepts: Accepts::Int(1, 4),
        default: "1",
        help: "How many lines the footer keeps for chat.footer.command, 1 to 4, whatever it printed, so the composer never moves.",
    },
    Key {
        id: "chat.header.command",
        accepts: Accepts::Shell,
        default: "",
        help: "A command whose first printed line, ANSI colours kept, shows right of an agent pane's title. It runs as chat.footer.command does.",
    },
    Key {
        id: "chat.header.every",
        accepts: Accepts::Int(0, 86400),
        default: "0",
        help: "How often, in seconds, chat.header.command runs again; 0 runs it only when the pane changes.",
    },
    Key {
        id: "strip.command",
        accepts: Accepts::Shell,
        default: "",
        help: "A command whose last printed line, ANSI colours kept, fills the window's bottom row in place of the usage strip. It runs through /bin/sh -c in the space's directory, with a JSON context (space, panes, agents, usage board) on stdin, when the space, its agents or the usage board change and every strip.every seconds. `wheel strip usage --text` prints the usage strip as such a line.",
    },
    Key {
        id: "strip.artifact",
        accepts: Accepts::List,
        default: "",
        help: "A plugin pane, as <plugin>:<pane>, that fills the window's bottom row right of the connection marks in place of the usage strip; empty draws the usage of every login. strip.command, when set, replaces either.",
    },
    Key {
        id: "strip.every",
        accepts: Accepts::Int(0, 86400),
        default: "0",
        help: "How often, in seconds, strip.command runs again; 0 runs it only when the space, its agents or the usage board change.",
    },
    Key {
        id: "code.theme",
        accepts: Accepts::Choice(&["wheel-muted", "xcode", "github", "mono", "solarized"]),
        default: "wheel-muted",
        help: "The colours of code in chat.",
    },
    Key {
        id: "code.font",
        accepts: Accepts::Choice(&["sf-mono", "menlo", "monaco", "courier-new"]),
        default: "sf-mono",
        help: "The typeface of code in chat.",
    },
    Key {
        id: "code.size",
        accepts: Accepts::Int(9, 20),
        default: "12",
        help: "The size of code in chat, in points, 9 to 20.",
    },
    Key {
        id: "code.inline",
        accepts: Accepts::Choice(&["box", "tint", "plain"]),
        default: "box",
        help: "How code inside a sentence is drawn: box (a rounded box behind it), tint (a flat tint) or plain.",
    },
    Key {
        id: "code.block.border",
        accepts: Accepts::Bool,
        default: "true",
        help: "Draw a hairline border around a code block.",
    },
    Key {
        id: "code.block.spacing",
        accepts: Accepts::Int(0, 32),
        default: "18",
        help: "The space above a code block, in points, 0 to 32.",
    },
    Key {
        id: "code.wrap",
        accepts: Accepts::Choice(&["scroll", "wrap"]),
        default: "scroll",
        help: "Whether a long line of code scrolls sideways or wraps, until the button on its block changes it.",
    },
    Key {
        id: "code.line_numbers",
        accepts: Accepts::Bool,
        default: "false",
        help: "Show line numbers beside code blocks.",
    },
];

/// The named key, or an error naming every key there is.
fn key(id: &str) -> Result<&'static Key, String> {
    KEYS.iter().find(|k| k.id == id).ok_or_else(|| {
        format!(
            "no setting {id}. Wheel's settings are: {}",
            KEYS.iter().map(|k| k.id).collect::<Vec<_>>().join(", ")
        )
    })
}

/// What one layer — one `wheel.toml` — contributes: the values it sets that wheel accepts, and
/// what is wrong with the ones it does not, keyed the same way.
#[derive(Default)]
struct Layer {
    sets: BTreeMap<&'static str, String>,
    /// Per key, why this layer does not set it although it tried: a value the key does not take, a
    /// value of the wrong type, or a file that could not be read at all (recorded against every
    /// key, since the file might have set any of them).
    problems: BTreeMap<&'static str, String>,
}

/// What the project at `cwd` sets: each of its files ([`crate::spaces::project_files`]) laid over
/// the one above it, so the nearest file's value for a key wins, and the problem of the file whose
/// value would have won is the one reported.
fn project_layer(cwd: &str) -> Layer {
    let mut out = Layer::default();
    for path in crate::spaces::project_files(cwd).iter().rev() {
        let layer = file(path);
        for (key, value) in layer.sets {
            out.problems.remove(key);
            out.sets.insert(key, value);
        }
        out.problems.extend(layer.problems);
    }
    out
}

/// What one `wheel.toml` sets. A file that is not there sets nothing, which is not a problem. A
/// file that cannot be read or parsed, and a value the key does not take, each set nothing and are
/// reported as a problem on every key they could have set: the layer below is in force, and a
/// person who wrote a value wheel refused has to be told, or the refusal lives only in the log.
///
/// A value is checked here, not only where it is written, because a person edits this file by hand
/// and nothing downstream re-checks what the daemon reports.
fn file(path: &Path) -> Layer {
    let whole = |why: String| Layer {
        sets: BTreeMap::new(),
        problems: KEYS.iter().map(|k| (k.id, why.clone())).collect(),
    };
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Layer::default(),
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "a wheel.toml cannot be read; it sets nothing");
            return whole(format!("{} cannot be read: {e}", path.display()));
        }
    };
    let table: toml::Table = match toml::from_str(&text) {
        Ok(table) => table,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "a wheel.toml is not valid TOML; it sets nothing");
            return whole(format!("{} is not valid TOML: {e}", path.display()));
        }
    };
    read(&table, path)
}

/// What the tables of one `wheel.toml`, or of one preset in it, set.
fn read(table: &toml::Table, path: &Path) -> Layer {
    let mut layer = Layer::default();
    for k in KEYS {
        let Some(value) = at(table, k.id) else {
            continue;
        };
        if let (Accepts::Patterns | Accepts::Snippets, toml::Value::Array(items)) = (k.accepts, value) {
            let (kept, problems) = match k.accepts {
                Accepts::Snippets => crate::snippets::from_file(items),
                _ => crate::link_patterns::from_file(items),
            };
            if !problems.is_empty() {
                tracing::warn!(path = %path.display(), key = k.id, ?problems, "a wheel.toml has list entries wheel does not take; they are skipped");
                layer
                    .problems
                    .insert(k.id, format!("{}: {}", path.display(), problems.join("; ")));
            }
            if problems.len() < items.len() || items.is_empty() {
                layer.sets.insert(k.id, kept);
            }
            continue;
        }
        let written = match (k.accepts, value) {
            (_, toml::Value::String(text)) => Some(text.clone()),
            (Accepts::Int(..) | Accepts::Slider { .. }, toml::Value::Integer(n)) => Some(n.to_string()),
            (Accepts::Float(..), toml::Value::Float(n)) => Some(n.to_string()),
            (Accepts::Float(..), toml::Value::Integer(n)) => Some(n.to_string()),
            (Accepts::Bool, toml::Value::Boolean(b)) => Some(b.to_string()),
            (Accepts::Choice(_), toml::Value::Integer(n)) => Some(n.to_string()),
            _ => None,
        };
        let Some(text) = written.as_deref() else {
            tracing::warn!(path = %path.display(), key = k.id, kind = value.type_str(), "a wheel.toml sets a key to something of the wrong type; it is ignored");
            let kind = value.type_str();
            let article = if kind.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" };
            layer.problems.insert(
                k.id,
                format!(
                    "{} sets {} to {article} {kind}, which that key does not take; it is ignored",
                    path.display(),
                    k.id,
                ),
            );
            continue;
        };
        match k.accepts.take(text) {
            Ok(value) => {
                layer.sets.insert(k.id, value);
            }
            Err(why) => {
                tracing::warn!(path = %path.display(), key = k.id, %why, "a wheel.toml sets a key to a value it does not take; it is ignored");
                layer
                    .problems
                    .insert(k.id, format!("{}: {why}", path.display()));
            }
        }
    }
    layer
}

/// The value a dotted key names in `table`, walking one table per segment.
fn at<'a>(table: &'a toml::Table, id: &str) -> Option<&'a toml::Value> {
    let Some((head, rest)) = id.split_once('.') else {
        return table.get(id);
    };
    at(table.get(head)?.as_table()?, rest)
}

/// Write `value` at a dotted key in `table`, making the tables on the way and leaving every other
/// key in them, and every comment around them, as it was. Refused when something on the way is not
/// a table, rather than replacing whatever a person put there.
fn put(
    table: &mut dyn toml_edit::TableLike,
    id: &str,
    value: toml_edit::Value,
) -> Result<(), String> {
    let Some((head, rest)) = id.split_once('.') else {
        let mut new = value;
        // Replace the value where it stands: inserting would rebuild the key and drop the comment
        // above it, and the new value keeps the old one's trailing comment.
        match table.get_mut(id) {
            Some(item) => {
                if let Some(old) = item.as_value() {
                    *new.decor_mut() = old.decor().clone();
                }
                *item = toml_edit::Item::Value(new);
            }
            None => {
                table.insert(id, toml_edit::Item::Value(new));
            }
        }
        return Ok(());
    };
    if table.get(head).is_none() {
        table.insert(head, toml_edit::Item::Table(toml_edit::Table::new()));
    }
    let Some(inner) = table.get_mut(head).and_then(|i| i.as_table_like_mut()) else {
        return Err(format!(
            "{head} in this wheel.toml is not a table, so {id} cannot be written under it"
        ));
    };
    put(inner, rest, value)
}

impl AppState {
    /// The machine-wide file: `~/.wheel/wheel.toml` unless wheeld was started with `--machine-file`.
    pub fn machine_file(&self) -> PathBuf {
        self.machine_file.clone()
    }

    /// The id of the space `space` names; an error when it names none.
    pub(crate) fn settings_space_id(&self, space: Option<&str>) -> Result<String, String> {
        self.settings_space(space)?
            .map(|(id, _)| id)
            .ok_or_else(|| "no space to run in; run from a Wheel pane, or name one with --space".into())
    }

    /// Which space a settings call resolves its project layer against, and that space's directory:
    /// the one named, else none at all — a machine-wide view, which is what a client with no
    /// space open has to show. The daemon has no active space to fall back on (ADR-0022). A named
    /// space that does not exist is refused rather than quietly answered with the machine view,
    /// because a mistyped id must not look like a project that sets nothing.
    pub(crate) fn settings_space(
        &self,
        space: Option<&str>,
    ) -> Result<Option<(String, String)>, String> {
        // No lock without a space: a machine setting is read while the spaces lock is held.
        let Some(id) = space.map(str::to_string) else {
            return Ok(None);
        };
        let spaces = self.spaces.lock().unwrap();
        spaces
            .spaces
            .iter()
            .find(|s| s.id == id)
            .map(|s| Some((s.id.clone(), s.dir())))
            .ok_or(format!("no space {id}"))
    }

    /// Every setting, resolved for one space — its project file over the machine file over the
    /// built-in default — in key order, and **which space that was**: the one named, or
    /// `None` when none was named. The caller is
    /// told rather than assuming, so a reply and a broadcast cannot label a list with a space it
    /// was not resolved for.
    pub fn settings_ls(
        &self,
        space: Option<&str>,
    ) -> Result<(Option<String>, Vec<SettingInfo>), String> {
        let resolved = self.settings_space(space)?;
        let machine_path = self.machine_file();
        let machine = file(&machine_path);
        let models: Vec<(&str, Vec<String>, Vec<String>)> = [Harness::Claude, Harness::Codex].into_iter().filter_map(|harness| {
            let (key, default) = (voice_model_key(harness)?, crate::driver::voice_model(harness)?);
            let listed: Vec<wheel_proto::ConfigChoice> = self.models_file(harness)
                .and_then(|path| std::fs::read(path).ok())
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default();
            let set = machine.sets.get(key).map_or(default, String::as_str);
            let (values, names) = model_choices(default, set, &listed);
            Some((key, values, names))
        }).collect();
        let project = match &resolved {
            Some((_, cwd)) => project_layer(cwd),
            None => Layer::default(),
        };
        let project_path = resolved
            .as_ref()
            .map(|(_, cwd)| Path::new(cwd).join(FILE).display().to_string());
        // Resolved through symlinks, as `wheel space new` resolves a space's folder, so a client finds the
        // space open on a folder beside this file by comparing paths.
        let machine_shown = resolved_path(&machine_path).display().to_string();
        let settings = KEYS
            .iter()
            .map(|k| {
                let project_sets = (!machine_only(k.id))
                    .then(|| project.sets.get(k.id))
                    .flatten();
                // Roots have no fixed default: it follows the recent spaces.
                let default = match k.id {
                    SPACES_ROOTS => self.default_roots(),
                    _ => k.default.to_string(),
                };
                let (value, origin) = match (project_sets, machine.sets.get(k.id)) {
                    (Some(v), _) => (v.clone(), SettingOrigin::Project),
                    (None, Some(v)) => (v.clone(), SettingOrigin::Machine),
                    (None, None) => (default.clone(), SettingOrigin::Default),
                };
                // A path in effect is reported resolved, as a space's folder is held, so a client
                // comparing the two matches through a symlink.
                // A folder not made yet is resolved through the part of it that exists, as the
                // space later opened on it will be.
                let value = match k.accepts {
                    Accepts::Directory if !value.is_empty() => real_path(Path::new(&value)).display().to_string(),
                    _ => value,
                };
                // The project's problem first: it is the layer that would have won, so it is the
                // one a person is surprised by.
                let problem = project
                    .problems
                    .get(k.id)
                    .filter(|_| !machine_only(k.id))
                    .or_else(|| machine.problems.get(k.id))
                    .cloned();
                SettingInfo {
                    key: k.id.to_string(),
                    value,
                    origin,
                    default,
                    help: k.help.to_string(),
                    machine: machine.sets.get(k.id).cloned(),
                    project: project_sets.cloned(),
                    machine_only: machine_only(k.id),
                    problem,
                    kind: k.accepts.kind(),
                    choices: match k.accepts {
                        Accepts::Model => models.iter().find(|(key, ..)| *key == k.id).map(|(_, v, _)| v.clone()).unwrap_or_default(),
                        _ => k.accepts.choices(),
                    },
                    choice_names: models.iter().find(|(key, ..)| *key == k.id).map(|(_, _, n)| n.clone()).unwrap_or_default(),
                    min: k.accepts.bounds().map(|b| b.0),
                    max: k.accepts.bounds().map(|b| b.1),
                    step: k.accepts.slider().map(|s| s.0),
                    unit: k.accepts.slider().map(|s| s.1.to_string()),
                    machine_file: machine_shown.clone(),
                    project_file: project_path.clone(),
                }
            })
            .collect();
        Ok((resolved.map(|(id, _)| id), settings))
    }

    /// The model a voice agent for `harness` starts on: the one set, else the default.
    /// Where `harness`'s model list is kept; None for a program with no narrator.
    pub(crate) fn models_file(&self, harness: Harness) -> Option<PathBuf> {
        voice_model_key(harness).map(|key| self.instance_dir.join(format!("models-{key}.json")))
    }

    pub(crate) fn voice_model(&self, harness: Harness) -> Option<String> {
        let set = voice_model_key(harness).and_then(|key| file(&self.machine_file()).sets.get(key).cloned());
        set.or_else(|| crate::driver::voice_model(harness).map(str::to_string))
    }

    /// The shell a new terminal in the directory `cwd` starts: that directory's project files over
    /// the machine's, `None` when neither sets one and the login shell is meant. Takes the
    /// directory rather than a space so a restore, which opens terminals before its spaces are
    /// installed, resolves it the same way a new pane does.
    pub(crate) fn shell_in(&self, cwd: &str) -> Option<String> {
        let project = project_layer(cwd);
        let machine = file(&self.machine_file());
        project
            .sets
            .get(SHELL)
            .or_else(|| machine.sets.get(SHELL))
            .cloned()
    }

    /// One setting's value in force for `space`, for the thing that uses it. An error only when
    /// the space does not resolve; a key this build does not have is a programming error here, not
    /// a person's, so it is stated as one.
    pub(crate) fn setting(&self, id: &str, space: Option<&str>) -> Result<String, String> {
        let (_, settings) = self.settings_ls(space)?;
        Ok(settings
            .into_iter()
            .find(|s| s.key == id)
            .unwrap_or_else(|| panic!("{id} is not one of wheel's settings"))
            .value)
    }

    /// Every agent wheel has, in name order, with its command from this machine's settings and
    /// where that program is: the table `status` lists. Read from the settings file each time, so
    /// a command a person changes is in force at the next start. `skills` is empty: scanning the
    /// agents' homes is `agent_status`'s work, so daemon start, a spawn and a setting change do
    /// not read every `SKILL.md`.
    pub fn agent_table(&self) -> Vec<wheel_proto::AgentInfo> {
        self.agents(None)
    }

    /// `agent_table` with each agent's skills scanned from its home and the open spaces' directories, for `status`.
    pub fn agent_status(&self, project_dirs: &[PathBuf]) -> Vec<wheel_proto::AgentInfo> {
        self.agents(Some(project_dirs))
    }

    fn agents(&self, scan_skills_in: Option<&[PathBuf]>) -> Vec<wheel_proto::AgentInfo> {
        let machine = file(&self.machine_file());
        agent_names()
            .into_iter()
            .map(|name| {
                let key = format!("agent.{name}.command");
                let command = machine.sets.get(key.as_str()).cloned().unwrap_or_else(|| {
                    KEYS.iter()
                        .find(|k| k.id == key)
                        .map(|k| k.default.to_string())
                        .unwrap_or_default()
                });
                let found = which(&command, &self.path());
                wheel_proto::AgentInfo {
                    name: name.to_string(),
                    command,
                    home: self.agent_home(name).map(|h| h.display().to_string()),
                    path: found.as_ref().ok().map(|p| p.display().to_string()),
                    found: found.is_ok(),
                    why: found.err(),
                    skills: scan_skills_in
                        .map(|dirs| self.agent_skills(name, dirs))
                        .unwrap_or_default(),
                }
            })
            .collect()
    }

    /// The skills in the agent's home: the `agent.<name>.home` setting, else the agent's own
    /// default, plus the open spaces' project skills. None for an agent wheel has no default home for.
    fn agent_skills(&self, name: &str, project_dirs: &[PathBuf]) -> Vec<wheel_proto::SkillInfo> {
        let home = self
            .agent_home(name)
            .map(|h| PathBuf::from(crate::dirs::expand_home(&h.to_string_lossy())))
            .or_else(|| crate::resume::Harness::parse(name)?.default_home());
        // Only Claude Code reads `.claude/skills` of a project.
        let projects = if name == "claude" { project_dirs } else { &[] };
        let mut found = home
            .map(|h| crate::skills::scan_kept(&h, projects))
            .unwrap_or_default();
        if name == "claude" {
            for command in crate::skills::claude_builtins() {
                if !found.iter().any(|s| s.name == command.name) {
                    found.push(command);
                }
            }
            found.sort_by(|a, b| a.name.cmp(&b.name));
        }
        found
    }

    /// The configuration directory `agent.<name>.home` sets, when it is set: what the agent's
    /// panes run with unless a pane saved one of its own. None leaves the agent its own default.
    pub(crate) fn agent_home(&self, name: &str) -> Option<PathBuf> {
        let machine = file(&self.machine_file());
        machine
            .sets
            .get(format!("agent.{name}.home").as_str())
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
    }

    /// Log each agent with where its program resolved, as the daemon starts and after every
    /// change to an agent setting.
    pub fn log_agents(&self) {
        for agent in self.agent_table() {
            tracing::info!(agent = %agent.name, command = %agent.command, home = ?agent.home, path = ?agent.path, found = agent.found, why = ?agent.why, "agent resolved");
        }
    }

    /// The agent a new agent pane runs when nobody named one.
    pub fn agent_default(&self) -> String {
        let machine = file(&self.machine_file());
        machine
            .sets
            .get(AGENT_DEFAULT)
            .cloned()
            .unwrap_or_else(|| "claude".into())
    }

    /// Name which daemon this is. The first call wins; a state never named is the default
    /// instance, sharing the machine file's settings.
    pub fn set_instance(&self, instance: Instance) {
        self.logship.set_instance(&instance.name);
        let _ = self.instance.set(instance);
    }

    /// The address the remote listener binds, when this instance has one set. Read from this
    /// machine's file as the daemon starts.
    pub fn remote_listen(&self) -> Option<String> {
        self.instance_setting("remote", "listen", Accepts::Listen)
    }

    pub(crate) fn tailnet_enabled(&self) -> bool {
        self.instance_setting("server", "tailnet.enabled", Accepts::Bool).as_deref() == Some("true")
    }

    pub(crate) fn tailnet_allow(&self) -> Vec<String> {
        self.instance_setting("server", "tailnet.allow", Accepts::List)
            .map(|list| list.split(',').map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
            .unwrap_or_default()
    }

    /// The machine-file key this instance reads for `<section>.<leaf>`; none for a throwaway.
    fn instance_key(&self, section: &str, leaf: &str) -> Option<String> {
        match self.instance.get() {
            Some(i) if i.throwaway => None,
            Some(i) if i.name != wheel_proto::DEFAULT_INSTANCE => Some(format!("{section}.{}.{leaf}", i.name)),
            _ => Some(format!("{section}.{leaf}")),
        }
    }

    /// Turn the tailnet node on or off in the key this instance reads, and give back the settings.
    pub(crate) fn tailnet_set(&self, enabled: bool) -> Result<(Option<String>, Vec<SettingInfo>), String> {
        let id = self.instance_key("server", "tailnet.enabled").ok_or("a throwaway wheeld has no tailnet node")?;
        let (path, inside) = self.settings_file(None, true)?;
        let value = Accepts::Bool.toml(if enabled { "true" } else { "false" });
        {
            let _one = self.settings_write.lock().unwrap();
            rewrite(&path, inside.as_deref(), &id, |table| put(table.as_table_mut(), &id, value).map(|()| true))?;
        }
        tracing::info!(key = %id, enabled, path = %path.display(), "setting written");
        self.settings_ls(None)
    }

    pub(crate) fn instance_name(&self) -> String {
        self.instance.get().map_or_else(|| wheel_proto::DEFAULT_INSTANCE.to_string(), |i| i.name.clone())
    }

    /// A setting every instance on a machine reads from the one machine file but must not share:
    /// the default instance reads `<section>.<leaf>`, any other (the dev build, `wheel-dev`) reads
    /// `<section>.<instance>.<leaf>` and never the default's, so two daemons never bind one port
    /// or ship into one log stream. A throwaway daemon reads neither. The value goes through
    /// `accepts` like any other setting; empty or refused counts as unset.
    pub(crate) fn instance_setting(
        &self,
        section: &str,
        leaf: &str,
        accepts: Accepts,
    ) -> Option<String> {
        let key = self.instance_key(section, leaf)?;
        let text = std::fs::read_to_string(self.machine_file()).ok()?;
        let table: toml::Table = toml::from_str(&text).ok()?;
        // As `config set` writes them: a switch as a bool, a list as an array of strings.
        let raw = match at(&table, &key)? {
            toml::Value::String(raw) => raw.clone(),
            toml::Value::Boolean(on) => on.to_string(),
            toml::Value::Array(items) => items.iter().filter_map(toml::Value::as_str).collect::<Vec<_>>().join(","),
            _ => return None,
        };
        accepts.take(&raw).ok().filter(|v| !v.is_empty())
    }

    /// The named agent as `agent_table` lists it, or why it cannot be run: no such agent, or its
    /// program was not found.
    pub(crate) fn agent_ready(&self, name: &str) -> Result<wheel_proto::AgentInfo, String> {
        let table = self.agent_table();
        let info = table.into_iter().find(|a| a.name == name).ok_or_else(|| {
            format!(
                "no agent {name}: wheel's agents are {}",
                agent_names().join(", ")
            )
        })?;
        if let Some(why) = &info.why {
            return Err(format!("agent {name} cannot start: {why}"));
        }
        Ok(info)
    }

    /// Write one setting into the machine-wide file, or into `space`'s own, and give back every
    /// setting as it now resolves for that space.
    ///
    /// The file keeps every other key it held: it is read, the one key replaced, and the whole
    /// document written back through a temporary file and a rename, so a crash mid-write leaves the
    /// file that was there. Comments, blank lines and key order in a hand-written file survive.
    pub fn setting_set(
        &self,
        id: &str,
        value: &str,
        space: Option<&str>,
        machine: bool,
    ) -> Result<(Option<String>, Vec<SettingInfo>), String> {
        let k = key(id)?;
        if machine_only(id) && !machine {
            return Err(format!(
                "{id} belongs to this machine: write it with --machine"
            ));
        }
        let value = k.accepts.take(value)?;
        let (path, inside) = self.settings_file(space, machine)?;
        {
            // One writer at a time, for both files: the write is a read, a change and a rename, and
            // two of them interleaved would drop whichever key the loser read before the winner
            // wrote.
            let _one = self.settings_write.lock().unwrap();
            rewrite(&path, inside.as_deref(), k.id, |table| {
                put(table.as_table_mut(), k.id, k.accepts.toml(&value)).map(|()| true)
            })?;
        }
        tracing::info!(key = %k.id, %value, path = %path.display(), machine, "setting written");
        if k.id.starts_with("agent.") {
            self.log_agents();
        }
        // Resolved for the space in context, machine write included, so the caller and every
        // other client are told what is in force there rather than what was just written — a
        // project value still wins over a machine write, and this is where that is visible.
        self.settings_ls(space)
    }

    /// Remove one setting from the machine-wide file or `space`'s own, so the layer below it is
    /// in force, and give back every setting as it now resolves for that space. A file that does
    /// not set the key, or does not exist, is left as it is; the rest of a file that does is kept,
    /// as a write keeps it, and a table the removal leaves empty goes with it.
    pub fn setting_unset(
        &self,
        id: &str,
        space: Option<&str>,
        machine: bool,
    ) -> Result<(Option<String>, Vec<SettingInfo>), String> {
        let k = key(id)?;
        let (path, inside) = self.settings_file(space, machine)?;
        let removed = {
            let _one = self.settings_write.lock().unwrap();
            path.exists()
                && rewrite(&path, inside.as_deref(), k.id, |table| {
                    Ok(unput(table.as_table_mut(), k.id))
                })?
        };
        tracing::info!(key = %k.id, path = %path.display(), machine, removed, "setting removed");
        if k.id.starts_with("agent.") {
            self.log_agents();
        }
        self.settings_ls(space)
    }

    /// Creates the layer's `wheel.toml` empty when it is absent, so a client can open it for editing.
    pub fn settings_file_ensure(&self, space: Option<&str>, machine: bool) -> Result<(), String> {
        let (path, _) = self.settings_file(space, machine)?;
        let _one = self.settings_write.lock().unwrap();
        if !path.exists() {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            std::fs::write(&path, "").map_err(|e| format!("{}: {e}", path.display()))?;
            tracing::info!(path = %path.display(), machine, "settings file created");
        }
        Ok(())
    }

    /// The file a write or a removal changes: this machine's, or the `wheel.toml` of the space
    /// named. With no space named only this machine's can be.
    ///
    /// The space is resolved even for this machine's file: the change is answered with the list
    /// resolved for it, so a space that does not exist has to refuse before the file changes, not
    /// after.
    ///
    /// With the file comes the directory it may be written inside: the space's directory for a
    /// project file, none for this machine's.
    fn settings_file(
        &self,
        space: Option<&str>,
        machine: bool,
    ) -> Result<(PathBuf, Option<PathBuf>), String> {
        let resolved = self.settings_space(space)?;
        if machine {
            return Ok((self.machine_file(), None));
        }
        match resolved {
            Some((_, cwd)) => Ok((Path::new(&cwd).join(FILE), Some(PathBuf::from(cwd)))),
            None => Err(
                "no space to resolve a project setting against; make one with `wheel space new [--dir <dir>]`, name one with --space, or write this machine's file with --machine"
                    .into(),
            ),
        }
    }
}

/// The absolute path of the program a command line starts: its first word as written when that has
/// a directory in it, else the first directory on `path` that holds an executable file of that
/// name. Why not, when it is nowhere.
fn which(command: &str, path: &str) -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    let runs = |p: &Path| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    let Some(program) = crate::claude::words(command).into_iter().next() else {
        return Err("the command is empty".into());
    };
    if program.contains('/') {
        let path = PathBuf::from(&program);
        return match runs(&path) {
            true => Ok(path),
            false => Err(format!("{program} is not an executable file")),
        };
    }
    std::env::split_paths(path)
        .map(|dir| dir.join(&program))
        .find(|p| runs(p))
        .ok_or_else(|| format!("{program} is not on PATH"))
}

/// Remove a dotted key from `table`, and every table on its way that is left empty. Whether
/// there was a key to remove; a parent that is not a table holds no such key.
fn unput(table: &mut dyn toml_edit::TableLike, id: &str) -> bool {
    unput_path(table, &id.split('.').collect::<Vec<_>>())
}

/// `unput` for a key given part by part, so a part may itself hold a dot.
fn unput_path(table: &mut dyn toml_edit::TableLike, path: &[&str]) -> bool {
    let Some((head, rest)) = path.split_first() else {
        return false;
    };
    if rest.is_empty() {
        return table.remove(head).is_some();
    }
    let Some(inner) = table.get_mut(head).and_then(|i| i.as_table_like_mut()) else {
        return false;
    };
    let removed = unput_path(inner, rest);
    if removed && inner.is_empty() {
        table.remove(head);
    }
    removed
}

/// Change the TOML file at `path` with `change`, which says whether it changed anything; a change
/// that changed nothing writes nothing. Every other key in the file is left as it was. Whether the
/// file was written.
///
/// A file that cannot be parsed refuses the change rather than having its keys replaced.
/// The new text goes to a temporary file in the same directory, is flushed to disk, and is renamed
/// over the target, so a crash leaves either the old file or the new one and never half of each;
/// the temporary name carries the process and the key so two writers never share one.
///
/// A `wheel.toml` that is a symlink is written *through*, so a person who keeps their
/// configuration elsewhere and links to it keeps the link. `inside` bounds that: a project file
/// passes its space's directory and is refused when its real path is outside it, so a cloned
/// project whose `wheel.toml` links elsewhere cannot make Wheel write there (reads still follow
/// the link). Only this machine's file passes `None` and writes through any link.
///
/// The file is edited in place as a document, so a comment, a blank line and the order of keys a
/// person wrote by hand survive the change.
pub(crate) fn rewrite(
    path: &Path,
    inside: Option<&Path>,
    id: &str,
    change: impl FnOnce(&mut toml_edit::DocumentMut) -> Result<bool, String>,
) -> Result<bool, String> {
    let real = real_path(path);
    if let Some(root) = inside {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        if !real.starts_with(&root) {
            return Err(format!(
                "{} links to {}, outside {}; Wheel writes only inside the project",
                path.display(),
                real.display(),
                root.display()
            ));
        }
    }
    let path = &real;
    let mut doc: toml_edit::DocumentMut = match std::fs::read_to_string(path) {
        Ok(text) => text
            .parse()
            .map_err(|e| format!("{} is not valid TOML: {e}", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => toml_edit::DocumentMut::new(),
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    };
    if !change(&mut doc)? {
        return Ok(false);
    }
    let text = doc.to_string();
    let tmp = path.with_file_name(format!(
        "{FILE}.{}.{}.tmp",
        std::process::id(),
        id.replace('.', "-")
    ));
    let flush = |tmp: &Path| -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::File::create(tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()
    };
    if let Err(e) = flush(&tmp) {
        // Nothing is left in a person's project directory by a write that failed.
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write {}: {e}", tmp.display()));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write {}: {e}", path.display()));
    }
    Ok(true)
}

/// Where `path` really is: its nearest existing ancestor resolved through symlinks with the rest
/// joined on, so a file or folder not made yet is judged by where it would land. Unchanged when no
/// ancestor resolves.
fn real_path(path: &Path) -> PathBuf {
    for base in path.ancestors() {
        if let Ok(real) = base.canonicalize() {
            // Joining an empty rest would add a trailing `/`.
            return match path.strip_prefix(base) {
                Ok(rest) if !rest.as_os_str().is_empty() => real.join(rest),
                _ => real,
            };
        }
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_reported_file_path_has_its_folder_resolved() {
        let dir = crate::test_support::scratch();
        let real = dir.canonicalize().unwrap().join("real");
        std::fs::create_dir_all(&real).unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(super::resolved_path(&link.join("wheel.toml")), real.join("wheel.toml"));
        let missing = std::path::Path::new("/no/such/folder/wheel.toml");
        assert_eq!(super::resolved_path(missing), missing);
    }

    #[test]
    fn a_path_not_made_yet_resolves_through_its_nearest_existing_ancestor() {
        let dir = crate::test_support::scratch();
        let real = dir.canonicalize().unwrap().join("real");
        std::fs::create_dir_all(&real).unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(super::real_path(&link), real);
        assert_eq!(super::real_path(&link.join("a/b")), real.join("a/b"));
    }

    #[test]
    fn ordered_keeps_the_order_and_refuses_unknown_and_repeated_words() {
        let words = ["context", "directory", "branch"];
        assert_eq!(
            super::ordered(" branch, context ", &words).unwrap(),
            "branch,context"
        );
        assert_eq!(super::ordered("", &words).unwrap(), "");
        assert!(super::ordered("context,tokens", &words).unwrap_err().contains("tokens"));
        assert!(super::ordered("branch,branch", &words).unwrap_err().contains("twice"));
    }

    use super::*;

    /// The server makes the empty file a client is about to open, and leaves an existing one alone.
    #[test]
    fn settings_file_ensure_creates_an_absent_file_and_keeps_a_present_one() {
        let dir = crate::test_support::scratch();
        let machine = dir.join("home/.wheel").join(FILE);
        let state = crate::AppState::with_machine_file(
            "/dev/null".into(),
            "t".into(),
            dir.join("inst"),
            machine.clone(),
            "/bin/false".into(),
        );
        assert!(!machine.exists());
        state.settings_file_ensure(None, true).unwrap();
        assert_eq!(std::fs::read_to_string(&machine).unwrap(), "");
        std::fs::write(&machine, "[streams]\nship = \"make\"\n").unwrap();
        state.settings_file_ensure(None, true).unwrap();
        assert_eq!(std::fs::read_to_string(&machine).unwrap(), "[streams]\nship = \"make\"\n");
        assert!(state.settings_file_ensure(None, false).is_err());
    }

    /// A dotted key reaches into nested tables, and writing one leaves everything else in place.
    #[test]
    fn a_dotted_key_is_read_and_written_without_disturbing_the_file() {
        let mut doc: toml_edit::DocumentMut =
            "other = 1\n[browser]\nhomepage = \"https://one.example\"\nzoom = 2\n"
                .parse()
                .unwrap();
        let read =
            |doc: &toml_edit::DocumentMut| -> toml::Table { doc.to_string().parse().unwrap() };
        let table = read(&doc);
        assert_eq!(
            at(&table, "browser.homepage").and_then(|v| v.as_str()),
            Some("https://one.example")
        );
        assert!(at(&table, "browser.nothing").is_none());
        assert!(at(&table, "other.homepage").is_none(), "not a table");

        put(
            doc.as_table_mut(),
            "browser.homepage",
            "https://two.example".into(),
        )
        .unwrap();
        let table = read(&doc);
        assert_eq!(
            at(&table, "browser.homepage").and_then(|v| v.as_str()),
            Some("https://two.example")
        );
        assert_eq!(
            at(&table, "browser.zoom").and_then(|v| v.as_integer()),
            Some(2)
        );
        assert_eq!(at(&table, "other").and_then(|v| v.as_integer()), Some(1));

        // A key whose parent is not a table is refused rather than replacing what is there.
        assert!(put(doc.as_table_mut(), "other.homepage", "x".into()).is_err());
        assert_eq!(
            at(&read(&doc), "other").and_then(|v| v.as_integer()),
            Some(1)
        );

        // A key nothing has written yet makes its tables on the way.
        let mut fresh = toml_edit::DocumentMut::new();
        put(
            fresh.as_table_mut(),
            "browser.homepage",
            "about:blank".into(),
        )
        .unwrap();
        assert_eq!(
            at(&read(&fresh), "browser.homepage").and_then(|v| v.as_str()),
            Some("about:blank")
        );
    }

    /// A write changes the one key and leaves a hand-written file's comments, blank line and key
    /// order alone, through a temporary file that is renamed away.
    #[test]
    fn a_write_keeps_a_hand_written_files_comments_and_order() {
        let dir = crate::test_support::scratch();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        let before = "# my settings\nzzz = 1\n\n[browser]\n# where new panes go\nhomepage = \"about:blank\" # keep\naaa = 2\n";
        std::fs::write(&path, before).unwrap();

        let wrote = rewrite(&path, None, HOMEPAGE, |doc| {
            put(doc.as_table_mut(), HOMEPAGE, "https://two.example".into()).map(|()| true)
        })
        .unwrap();
        assert!(wrote);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            before.replace("\"about:blank\"", "\"https://two.example\"")
        );
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(
            left,
            [std::ffi::OsString::from(FILE)],
            "a temp file was left behind"
        );

        let removed = rewrite(&path, None, HOMEPAGE, |doc| {
            Ok(unput(doc.as_table_mut(), HOMEPAGE))
        })
        .unwrap();
        assert!(removed);
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(
            after.contains("# my settings")
                && after.contains("zzz = 1")
                && after.contains("aaa = 2"),
            "{after}"
        );
    }

    /// What a value has to look like, and what the refusal says.
    #[test]
    fn a_page_setting_takes_a_url_a_file_or_about_blank() {
        for good in [
            "https://example.com",
            "http://127.0.0.1:8080/x",
            "file:///Users/me/notes/index.html",
            "file://localhost/tmp/a%20b.html",
            "about:blank",
            "  https://trimmed.example  ",
        ] {
            assert_eq!(
                Accepts::Page.take(good).unwrap(),
                good.trim(),
                "{good:?} is a page"
            );
        }
        // A scheme is case-insensitive, as schemes are.
        for good in ["HTTPS://Example.com", "HtTp://host/x"] {
            assert_eq!(
                Accepts::Page.take(good).unwrap(),
                good,
                "{good:?} is a page, stored as typed"
            );
        }
        for bad in [
            "example.com",
            // A file on another host, or with no absolute path, is no file on this machine.
            "file://otherhost/etc/passwd",
            "file:relative.html",
            "file:///",
            "data:text/html,<p>x",
            "javascript:alert(1)",
            "",
            "about:config",
            // No host: only a port, only userinfo, or neither.
            "http://:80",
            "https://@/",
            "http://user@",
            "https://",
            // Whitespace means it was never a URL.
            "https://a b/c",
            "https://host/a b",
        ] {
            let e = Accepts::Page.take(bad).unwrap_err();
            assert!(e.contains("http://"), "{bad:?}: {e}");
        }
    }

    /// `logs.push_url` and `push.apns.server` send over TLS, or in the clear to this machine only.
    #[test]
    fn a_push_url_in_the_clear_is_for_this_machine_only() {
        for good in ["", "https://logs.example/loki/api/v1/push", "http://127.0.0.1:3100/loki/api/v1/push"] {
            assert_eq!(Accepts::PushUrl.take(good).unwrap(), good);
        }
        let refused = Accepts::PushUrl.take("http://10.0.0.5:3100/loki/api/v1/push").unwrap_err();
        assert!(refused.contains("in the clear") && refused.contains("https://"), "{refused}");
    }

    /// A key wheel does not have is refused, and the refusal names the ones it does.
    #[test]
    fn an_unknown_key_names_the_keys_there_are() {
        assert!(key("browser.homepage").map(|k| k.id).is_ok());
        let e = key("browser.homepge").map(|k| k.id).unwrap_err();
        assert!(e.contains("browser.homepage"), "{e}");
    }

    /// The agents are the `agent.<name>.command` keys, and the default must be one of them.
    #[test]
    fn the_default_agent_is_one_of_the_agents() {
        assert_eq!(agent_names(), ["claude", "codex", "pi"]);
        assert_eq!(Accepts::Agent.take(" codex ").unwrap(), "codex");
        let e = Accepts::Agent.take("gemini").unwrap_err();
        assert!(e.contains("claude, codex, pi"), "{e}");
        assert!(Accepts::Command.take("  ").is_err());
        assert_eq!(
            Accepts::Command
                .take(" wheel-fake-agent --replay x ")
                .unwrap(),
            "wheel-fake-agent --replay x"
        );
    }
}
