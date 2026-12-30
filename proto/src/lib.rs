//! The wire protocol between `wheeld` and its clients: one JSON object per WebSocket text frame.
//!
//! A client connects to `ws://<host>/ws?token=<token>`; the token is the contents of the daemon's
//! token file, readable only by the user. Requests from a browser (anything carrying an `Origin`
//! header) are refused.
//!
//! A client sends [`ClientMsg`]; the daemon answers with [`ServerMsg`]. A request may carry a
//! `req` id, which the daemon copies onto the reply so a client can match them.
//! A terminal's bytes never travel on this socket: each terminal streams on a WebSocket of its own
//! (`GET /term/<id>`, [`term_stream_target`]), its output and input as binary frames.

#[cfg(feature = "fetch")]
pub mod fetch;
mod finder;
#[cfg(feature = "hosts")]
pub mod hosts;
mod ops;
pub mod pane_ref;
#[cfg(feature = "tls")]
pub mod net;
#[cfg(feature = "pairing")]
pub mod pairing;
#[cfg(feature = "tls")]
pub mod tls;
pub use finder::{TermText, TextFinder};
pub use ops::{offered, op_of, ops, Mismatch, Offer, Refused, BREAKS, COMPAT, EVENTS, QUIET_OPS};

use serde::{Deserialize, Serialize};

pub const DEFAULT_LISTEN: &str = "127.0.0.1:7420";

/// The message of the `error` event (no `turn`) an agent sends last, when it ends for good.
pub const AGENT_ENDED: &str = "agent ended";

/// The notice a restored agent puts up when its agent did not reopen the saved conversation —
/// it may be deleted, or the reopen may simply have failed. The agent goes on in a new conversation, and the
/// saved id is kept rather than replaced, so a load that failed once is tried again next time.
/// The wording does not assert the conversation is gone, because this cannot tell.
pub const AGENT_NOT_REOPENED: &str =
    "agent ended: could not reopen that conversation, so this is a new one";

/// The daemon instance a release build runs as. An instance's files live under
/// [`support_dir`] (token, saved spaces, `machine` artifacts) and [`log_dir`];
/// the dev build runs as `wheel-dev`, so the two never share a token or a layout.
pub const DEFAULT_INSTANCE: &str = "wheel";

/// The protocol this build speaks, which `status` reports as `protocol` (1 when absent): a label
/// for logs and reports. No client decides anything from it; what a client may send is the
/// server's `ops`, and whether it can connect is `compat` (ADR-0050).
pub const PROTOCOL_VERSION: u32 = 60;

/// The largest body `PUT /render/<id>` takes, and the file limit of `PUT /uploads/<pane>/<name>`
/// (protocol 3) while `uploads.file_limit` is not set: 100 MB.
pub const UPLOAD_MAX_BYTES: u64 = 100 << 20;

/// The most `uploads.file_limit` can be set to, in MB.
pub const UPLOAD_LIMIT_MAX_MB: u64 = 500;

/// Where a client puts its answer to `render_pane` or `inspect_pane` `id` (a PNG, or with `film`
/// the movie's frames and milliseconds and the movie), as the raw body of a `PUT` with its token.
pub fn render_target(id: u64, film: Option<(u64, u64)>) -> String {
    match film {
        Some((frames, millis)) => format!("/render/{id}?frames={frames}&millis={millis}"),
        None => format!("/render/{id}"),
    }
}

/// Where a client opens terminal `id`'s stream, a WebSocket of its own, with the same token as
/// `/ws`. wheeld sends [`TermStreamMsg::Attached`] as a text frame, then the replay and live output
/// as binary frames (where one frame ends has no meaning), and [`TermStreamMsg::Exited`] when the
/// shell ends; every binary frame the client sends is input. `from`, the [`TermPosition`] a
/// client had reached on an earlier stream, asks for only the output since then, which wheeld
/// sends while it still holds it (`resumed`). `whole_lines` writes each soft-wrapped line of the
/// replay whole, for a reader matching text rather than a terminal drawing it.
pub fn term_stream_target(id: &str, from: Option<&TermPosition>, whole_lines: bool) -> String {
    let mut query = vec![];
    if let Some(from) = from {
        query.push(format!("from={}.{}", from.epoch, from.offset));
    }
    if whole_lines {
        query.push("whole_lines=1".to_owned());
    }
    match query.is_empty() {
        true => format!("/term/{id}"),
        false => format!("/term/{id}?{}", query.join("&")),
    }
}

/// Terminal `id`'s stream for input alone: wheeld sends nothing on it, so a client that only types
/// (`wheel term send`) is not sent a replay it would drop.
pub fn term_input_target(id: &str) -> String {
    format!("/term/{id}?output=none")
}

/// The WebSocket URL of `target` (a path and query, such as [`term_stream_target`]'s) on the
/// wheeld whose control socket is `ws` (`ws[s]://<authority>/ws?token=<token>`), with the same
/// token. None when `ws` has no authority.
pub fn sibling_socket(ws: &str, target: &str) -> Option<String> {
    let (scheme, rest) = ws.split_once("://")?;
    let authority = rest.split(['/', '?']).next().filter(|a| !a.is_empty())?;
    let token = rest.split_once("?token=").map(|(_, t)| t.split('&').next().unwrap_or(t));
    let joiner = if target.contains('?') { '&' } else { '?' };
    Some(match token {
        Some(token) => format!("{scheme}://{authority}{target}{joiner}token={token}"),
        None => format!("{scheme}://{authority}{target}"),
    })
}

/// A place in one terminal's output: `epoch` names the screen it was written on (a new one each
/// time wheeld starts it, as hex so no JSON number rounds it), `offset` the bytes written before it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct TermPosition {
    pub epoch: String,
    pub offset: u64,
}

impl TermPosition {
    /// Reads `from`'s `<epoch>.<offset>`.
    pub fn parse(text: &str) -> Option<TermPosition> {
        let (epoch, offset) = text.split_once('.')?;
        (!epoch.is_empty() && epoch.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| Some(TermPosition { epoch: epoch.to_owned(), offset: offset.parse().ok()? }))?
    }
}

/// What a terminal's stream says besides its bytes, each a text frame.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TermStreamMsg {
    /// The `replay_bytes` binary bytes that follow come first; live output follows them. Unless
    /// `resumed`, they redraw the whole screen (its history, cells, modes and cursor) on a reset
    /// terminal, and the client resets its view first; a resumed replay is the output since the
    /// asked position and goes on the screen as it is. Sent on open and again whenever this stream
    /// fell behind and output was dropped. `at` is where the output stands after the replay.
    Attached {
        replay_bytes: usize,
        #[serde(default)]
        resumed: bool,
        at: TermPosition,
        /// The terminal's size when the replay was written, 0 when wheeld could not read it.
        #[serde(default)]
        cols: u16,
        #[serde(default)]
        rows: u16,
    },
    /// The shell ended; also sent right after the replay for a terminal that had already ended.
    /// wheeld closes the stream after it.
    Exited { code: Option<u32> },
}

fn first_protocol() -> u32 {
    1
}

/// Where an instance keeps its client token and saved spaces: `~/Library/Application Support` on
/// macOS, `$XDG_DATA_HOME` (`~/.local/share`) elsewhere. Fails when `HOME` is unset rather than
/// guessing a relative path.
pub fn support_dir(instance: &str) -> Result<std::path::PathBuf, std::env::VarError> {
    Ok(base_dir("Library/Application Support", "XDG_DATA_HOME", ".local/share")?.join(instance))
}

/// Where an instance writes `wheeld.log`: `~/Library/Logs` on macOS, `$XDG_STATE_HOME`
/// (`~/.local/state`) elsewhere.
pub fn log_dir(instance: &str) -> Result<std::path::PathBuf, std::env::VarError> {
    Ok(base_dir("Library/Logs", "XDG_STATE_HOME", ".local/state")?.join(instance))
}

fn base_dir(
    mac: &str,
    xdg: &str,
    xdg_default: &str,
) -> Result<std::path::PathBuf, std::env::VarError> {
    let home = std::path::PathBuf::from(std::env::var("HOME")?);
    Ok(pick_base(cfg!(target_os = "macos"), &home, mac, std::env::var_os(xdg), xdg_default))
}

/// [`base_dir`] with the platform and environment given.
fn pick_base(
    macos: bool,
    home: &std::path::Path,
    mac: &str,
    xdg: Option<std::ffi::OsString>,
    xdg_default: &str,
) -> std::path::PathBuf {
    if macos {
        return home.join(mac);
    }
    // The XDG spec ignores a relative value.
    xdg.map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(xdg_default))
}

/// Which registry an artifact belongs to: `project` is the space's own, `machine` is every project
/// on this machine. A project's artifact shadows a machine one of the same name.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactScope {
    Project,
    Machine,
}

/// The order a name with no scope is looked for in, so a project can shadow a machine-wide
/// artifact with its own.
pub const SCOPE_ORDER: [ArtifactScope; 2] = [ArtifactScope::Project, ArtifactScope::Machine];

impl ArtifactScope {
    /// The scope's name on the wire and in a message to a person.
    pub fn name(self) -> &'static str {
        match self {
            ArtifactScope::Project => "project",
            ArtifactScope::Machine => "machine",
        }
    }
}

/// Whether `name` is one plain path component, usable as a single directory name under a root the
/// daemon owns: not empty, no separator, not `.` or `..`, and not starting with `.` (a hidden name
/// is never served) or `-` (unusable as a command-line value). `what` names the kind of name in the
/// refusal. An artifact's name and a web pane's own directory name both go through this, so a name
/// refused in one place is refused in the other.
pub fn plain_name(what: &str, name: &str) -> Result<(), String> {
    let mut parts = std::path::Path::new(name).components();
    let one_component = matches!(parts.next(), Some(std::path::Component::Normal(first)) if first.to_str() == Some(name))
        && parts.next().is_none();
    if !one_component || name.starts_with('.') || name.starts_with('-') {
        return Err(format!(
            "{name:?} is not {what}: one plain name, no slash, not . or .., and not starting with . or -"
        ));
    }
    Ok(())
}

/// One file of a post: the name it takes inside the post's folder (a relative path, so a post
/// can hold `shots/a.png`) and the absolute path of the file it is copied from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PostFile {
    pub name: String,
    pub from: String,
}

/// Where a plugin package lives (ADR-0041): `project` (`<project>/.wheel/plugins/<id>/`),
/// `machine` (`~/.wheel/plugins/<id>/`) or `builtin` (compiled into wheeld).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PluginScope {
    Project,
    Machine,
    Builtin,
}

/// Which pane of which plugin a plugin pane shows: on the wire `{"plugin":"sample","pane":"counter"}`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PluginPaneRef {
    pub plugin: String,
    pub pane: String,
}

/// What a Files pane opens (ADR-0068): on the wire `{"dir":"/path"}` for a folder, shown as a
/// tree beside a viewer, `{"browse":"/path"}` for the same tree that may change its folder, or
/// `{"file":"/path"}` for one file with no tree. A relative path is read
/// against the pane's space's directory; `~` starts at the daemon user's home.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FilesPath {
    /// A folder whose root stays as given.
    Dir(String),
    /// A folder whose root the pane may change (`fs_set_root`).
    Browse(String),
    File(String),
}

/// What one entry of a Files pane's folder is, as `fs_list` reports it. A symlink reads as what
/// it points at.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FsKind {
    File,
    Dir,
    /// A socket, a pipe, a device: listed, never read.
    Other,
}

/// One entry of a folder in an `fs_list` reply. `modified` is milliseconds since the Unix epoch.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FsEntry {
    pub name: String,
    pub kind: FsKind,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<u64>,
}

/// A plugin package as `plugin_ls` lists it: its manifest (`wheel-plugin.toml`) read off disk.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PluginInfo {
    pub id: String,
    pub version: String,
    pub scope: PluginScope,
    /// The package's folder; None for a built-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// The manifest's `[plugin] icon`, a Lucide icon name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub panes: Vec<PluginPaneInfo>,
    /// The manifest's `[[view]]` entries (ADR-0064).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub views: Vec<PluginViewInfo>,
    /// The manifest's `[backend]` and the state of its process; None for a package without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<BackendInfo>,
    /// The manifest's `[agent] actions`: the actions, by their own names, any agent (an agent pane, or a
    /// terminal pane an agent runs in) may invoke with `plugin_action` (ADR-0045).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_actions: Vec<String>,
    /// The manifest's `[[link]]` entries; wheeld consults none of a project package's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<PluginLinkInfo>,
    /// Why the manifest could not be read; the package then lists no panes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// How a backend talks to wheeld: over its stdin and stdout (`stdio`, the default) or a unix
/// socket wheeld makes and names in the process's `WHEEL_PLUGIN_SOCKET` (`unix`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum BackendTransport {
    #[default]
    Stdio,
    Unix,
}

/// What a backend's process is doing now. `stopped`: never started, since nothing has read one of
/// its feeds; `starting`: spawned, `initialize` not answered yet; `running`; `exited`: it ended or
/// failed, and `error` says how and whether its `restart` policy starts it again
/// (`ended by signal 9; restarting in 1 s`, `exited with status 1; not restarted (restart = never)`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum BackendState {
    #[default]
    Stopped,
    Starting,
    Running,
    Exited,
}

/// A plugin's `[backend]` (ADR-0041) and its process as wheeld runs it for one space.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct BackendInfo {
    /// Run with `/bin/sh -c` in the package folder.
    pub command: String,
    #[serde(default)]
    pub transport: BackendTransport,
    /// When wheeld starts the process again after it ends unasked: `always`, `on-failure` (the
    /// default: any end but exit status 0) or `never`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub restart: String,
    /// Paths relative to the package folder (`*` matches any run of characters); a change to a
    /// matching file restarts the process while it runs or waits to restart.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub watch: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    /// Where wheeld connects to a backend it never starts: an `[[external_backend]]`'s `connect`
    /// (`unix:///…` or `ws://…`, never its token). None for a backend wheeld runs from `command`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect: Option<String>,
    /// A package's `[backend] connect` (`unix:///abs/path.sock`): at each start wheeld connects
    /// there first and runs `command` only when nothing accepts. While it holds such a
    /// connection `connect` is set too and the process is never stopped or signalled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attach: Option<String>,
    #[serde(default)]
    pub state: BackendState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// The loopback port wheeld gave the running process for its pages (`WHEEL_PLUGIN_PORT`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// The feeds and actions its `initialize` reply named, by their own names (`now`, not `clock.now`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub feeds: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
    /// What its `initialize` reply said each action does and takes, by action name: the text an
    /// agent reads before calling it. An action it says nothing about has no entry.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub help: std::collections::BTreeMap<String, String>,
    /// The video streams its `initialize` reply named (ADR-0053), by their own names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub streams: Vec<String>,
    /// The file its output and `log` messages go to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
    /// Why it is not running: a spawn failure, a failed `initialize`, how it exited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What a plugin pane renders from (`pane_data`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PaneData {
    pub pane: String,
    pub plugin: String,
    pub plugin_pane: String,
    /// The directory the script gets as `data.cwd`.
    pub dir: String,
    pub feeds: Vec<PaneFeed>,
}

/// One feed of a plugin pane, as `data.feed(feed, params)` reads it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PaneFeed {
    pub feed: String,
    pub params: serde_json::Value,
    /// A connection reads it for the pane now; false for one only wheeld's own run of the
    /// script reads.
    pub open: bool,
    pub value: Option<serde_json::Value>,
    /// The feed's backend is down and `value` is the last one it sent.
    pub stale: bool,
    /// Why there is no value.
    pub error: Option<String>,
}

/// One `[[pane]]` of a plugin's manifest.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PluginPaneInfo {
    pub id: String,
    pub title: String,
    /// The script, relative to the package's folder; empty for a pane that names a `page`.
    pub script: String,
    /// The `<plugin>.<feed>` whose document fills an agent pane's footer or the usage strip
    /// with items, for a pane that names no script and no page (ADR-0035).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<String>,
    /// The web page the pane shows (ADR-0080), a path the plugin's backend serves, or a file of
    /// the package's folder when it has none. A client opens it at `/artifacts/<pane>/<page>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    /// Paths relative to the package folder (`*` matches any run of characters); a change to a
    /// matching file reloads the page and restarts nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub watch: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
    /// What the pane is for, in a sentence: the text an agent reads to pick it. Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// An action an agent may invoke and what its backend says it does and takes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentActionHelp {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
}

/// What an agent needs to use one plugin: its panes and the actions it may invoke, each with its
/// text. The reply to `plugin_help`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PluginHelp {
    pub id: String,
    pub panes: Vec<PluginPaneInfo>,
    pub actions: Vec<AgentActionHelp>,
    /// Why the backend did not start, when it granted actions and could not be asked for their
    /// text: the panes and action names above still come from the manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend_error: Option<String>,
}

/// One `[[link]]` of a plugin's manifest: the addresses it previews and the backend action that
/// answers for them.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PluginLinkInfo {
    pub id: String,
    /// Globs over the address, `*` matching any run of characters.
    #[serde(rename = "match")]
    pub patterns: Vec<String>,
    pub action: String,
}

/// What a `[[link]]` action says about one address, drawn by a client over the link.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LinkCard {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Short facts, one per line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<String>,
    /// A longer text: a description or a snippet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub badges: Vec<LinkBadge>,
    /// The name and tone of the icon a client draws left of the link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<LinkTone>,
    /// A picture of what the link names: an http URL or a path on the wheeld's machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LinkBadge {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<LinkTone>,
}

/// The colour family of a state.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LinkTone {
    Neutral,
    Success,
    Done,
    Danger,
    Warning,
}

/// One `[[view]]` of a plugin's manifest: a full-screen view (ADR-0064), run as a pane script is.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PluginViewInfo {
    pub id: String,
    pub title: String,
    /// An SF Symbol name.
    pub icon: String,
    /// The script, relative to the package's folder.
    pub script: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
    /// A feed the view's `reads` match, drawn on its button (see [`ViewInfo::badge`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
}

/// One artifact as the daemon reads it: the `wheel.toml` entry that defines it, where its page
/// resolved to, and what is wrong with it. `problems` is empty for an artifact with nothing wrong;
/// everything else is reported whether or not there are problems, so a pane on a broken artifact
/// still says what it is.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ArtifactInfo {
    pub scope: ArtifactScope,
    pub name: String,
    /// The `wheel.toml` holding the entry: the space's for `project`, this machine's
    /// (`~/.wheel/wheel.toml`) for `machine`.
    pub entry: String,
    /// The folder the pane serves from: the real folder, links followed, holding the entry's real
    /// page. The entry's `path` as written when there is nothing there.
    pub dir: String,
    /// The page a pane opens, under `dir`: `index.html` for an entry naming a folder, the file's
    /// own name for one naming a file. None when the entry names nothing that is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    /// The page a `url` entry opens a browser pane on (ADR-0018). Set, `dir` is empty and `page`
    /// None: there is no folder, and the daemon does not start whatever serves the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The entry's `title`, or the artifact's name when it declares none.
    pub title: String,
    /// The entry's `description`: one sentence saying what the page is for. None when it declares
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The refresh command the entry declares. The daemon runs it for each pane showing the
    /// artifact — on open and on demand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// How often, in seconds, the entry asks for a refresh.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every: Option<u64>,
    /// The agent pane whose agent ends this artifact: the daemon deletes the artifact when that
    /// pane closes. None for an artifact nothing ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_with_pane: Option<String>,
    /// When the daemon deletes this artifact, in seconds since the Unix epoch. None for one that
    /// never expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    /// The artifact whose page draws this one, for a post: a folder of data with no page of its
    /// own (ADR-0010). `dir` is then the post's folder and `page` is None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<String>,
    /// The agent pane a page's Send types its answer into.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    /// The URL the daemon POSTs a page's Send to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook: Option<String>,
    /// What is wrong with this artifact, one line each: no `path`, a path with nothing there, a key
    /// nothing reads, an interval with no command or no positive number, a `pane` that is not a
    /// boolean, a folder with no `index.html`, a reserved `data/` directory.
    #[serde(default)]
    pub problems: Vec<String>,
    /// Who made the artifact and who changed it since, oldest first. Filled in by `artifact_show`
    /// only; empty for an artifact made before wheeld kept the log.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<ArtifactEvent>,
}

/// One line of an artifact's history: an agent made it, or changed a file in its folder.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ArtifactEvent {
    /// Seconds since the Unix epoch.
    pub at: u64,
    pub action: ArtifactAction,
    /// The pane the agent ran in.
    pub pane: String,
    /// The pane's name then: the one a person or an agent gave it, else its program's title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_name: Option<String>,
    /// The agent's name (`w12`), none for a pane with no agent in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    /// The conversation the agent was in, which outlives the pane and the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// For a change, the file written, relative to the artifact's folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactAction {
    Made,
    Changed,
    /// Its entry was deleted; the history of a name made again starts after it. Only in the
    /// log, never in a history.
    Removed,
}

/// The folder every page's `.wheel/` files are served from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageFiles {
    pub dir: String,
    /// The built-in files that differed from wheeld's copy; after an update, the ones written.
    pub files: Vec<String>,
    /// The folder holding what an update wrote over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<String>,
}

/// One built-in artifact: a page wheeld carries in its binary and installs, at machine scope, into
/// the instance directory's `artifacts/<name>/`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BuiltinInfo {
    pub name: String,
    /// The version this wheeld carries.
    pub shipped_version: u32,
    /// The version installed on this machine; None when it is not installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_version: Option<u32>,
    /// The installed files a person has changed or deleted since Wheel wrote them, by path inside
    /// the artifact's folder.
    #[serde(default)]
    pub edited_files: Vec<String>,
}

/// One installed file a person changed, and what an update would do to it: a unified diff from
/// the file as it is now to the version this wheeld carries (to nothing, when that version drops
/// the file).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EditedFile {
    pub path: String,
    pub diff: String,
}

/// What an update does with installed files a person changed: report them and change nothing
/// (`ask`), leave them as they are (`keep`), or overwrite them with the new version (`replace`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OnEdited {
    #[default]
    Ask,
    Keep,
    Replace,
}

/// One process a space started: what a client's process list shows in a row. A client nests rows
/// by `ppid`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProcInfo {
    pub pid: u32,
    pub ppid: u32,
    /// The pane whose terminal or agent started it; none for a detached process whose pane is
    /// unknown or has closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,
    /// The agent running in that pane (`claude`, `codex`, `pi`), when it runs one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The command as run: the command line, or for a Claude Code Bash-tool shell the command
    /// inside it.
    pub name: String,
    /// The full command line.
    pub command: String,
    /// CPU use as a percent of one core, as `ps` reports it.
    pub cpu: f32,
    /// Resident memory in kilobytes.
    pub mem_kb: u64,
    /// Seconds since it started.
    pub age_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// How it came to run, when its parent says: `typed in the terminal`, `Bash tool`, `LSP`,
    /// `started by <agent>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub how: Option<String>,
    /// For a process no pane holds any more, what ties it to this space ("detached from its
    /// pane", "a Claude Bash command run in this folder; its pane is unknown"); none for one
    /// still under its pane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detached: Option<String>,
}

/// One labelled value in a pane's info: what a person reads and copies.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InfoField {
    pub label: String,
    pub value: String,
    /// A line under the value saying what it is or how it is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// One pane's refresh runner: the command it runs for the artifact it shows, and what the last
/// run did. One per pane showing an artifact whose entry declares a command; a pane showing one
/// that declares none has no runner and no row.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RefreshInfo {
    pub pane: String,
    pub scope: ArtifactScope,
    /// The artifact's name.
    pub name: String,
    /// The real folder holding the entry's page.
    pub dir: String,
    /// The space directory the command runs in.
    pub cwd: String,
    /// The pane's data directory, the one place the command is given to write.
    pub data_dir: String,
    /// The command as the entry declared it at the last run, or at open before the first.
    pub command: String,
    /// How often, in seconds, the entry asks for a refresh, and what the pane's timer is doing
    /// about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every: Option<u64>,
    pub timer: TimerState,
    /// While `timer` is `backing_off`: the seconds the timer waits between runs now, longer than
    /// `every` because the last runs failed the same way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backoff_secs: Option<u64>,
    /// How many runs this runner has finished.
    pub runs: u64,
    /// The last run, or None before the first has finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<RunInfo>,
}

/// What a pane's refresh timer would do now — read when this record is made, not remembered from
/// the last tick, so it never describes a tick the entry has since outgrown.
///
/// A tick that cannot run skips instead of ending the timer, so an entry fixed later is picked up
/// at the next tick rather than needing the pane reopened.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TimerState {
    /// This pane has no timer: the entry declared no `every` when the pane opened it. Adding one
    /// takes effect the next time the pane shows the artifact, as adding a `command` does.
    #[default]
    Off,
    /// The command runs every `every` seconds for as long as the pane shows the artifact.
    Ticking,
    /// The command failed the same way several runs in a row, so the timer waits longer than
    /// `every` between runs (`backoff_secs`). A run that works, or fails differently, ends it.
    BackingOff,
    /// Skipping every tick, because the entry no longer asks for a run: it declares no `every`
    /// any more, or no `command`. Putting either back resumes the timer at the next tick.
    Idle,
    /// The timer is gone while its pane still shows the artifact, which only a fault inside the
    /// daemon does: nothing is on a timer for this pane until it shows the artifact again.
    Stopped,
}

/// What one refresh run did. A run that could not start has no exit
/// status and carries `error` instead, so a failure is never reported as a success with no output.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunInfo {
    /// When the run started, in milliseconds since the Unix epoch.
    pub started_ms: u64,
    pub duration_ms: u64,
    /// The command's exit status; None when it never ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    /// Why there is no exit status: the shell could not start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The tail of what the command wrote to standard error, however it ended.
    #[serde(default)]
    pub stderr_tail: String,
}

impl RunInfo {
    /// Whether the command ran and exited 0. Anything else — a non-zero status, a shell
    /// that would not start — is a failed run.
    pub fn ok(&self) -> bool {
        self.exit == Some(0)
    }
}

/// Which artifact a web pane shows: a scope and a name, never a path. Only [`ArtifactRef::new`]
/// makes one, and it is the only place a name is checked, so a reference that exists cannot name
/// anything outside its scope's root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactRef {
    scope: ArtifactScope,
    name: String,
}

impl ArtifactRef {
    /// `name` must be one plain path component, by [`plain_name`]'s rule.
    pub fn new(scope: ArtifactScope, name: &str) -> Result<ArtifactRef, String> {
        plain_name("an artifact name", name)?;
        Ok(ArtifactRef {
            scope,
            name: name.to_string(),
        })
    }

    pub fn scope(&self) -> ArtifactScope {
        self.scope
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

/// The colours a `diagram` is drawn in, each `#rrggbb`: the block's ground, a node's fill, the
/// fill of edge labels and notes, a subgraph's fill, a node's border, a subgraph's border, edges,
/// and labels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagramPalette {
    pub background: String,
    pub fill: String,
    pub fill_alt: String,
    pub ground: String,
    pub border: String,
    pub cluster_border: String,
    pub line: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ClientMsg {
    /// Ask for the daemon's state.
    Status {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
    },
    /// Restart wheeld by re-executing the program launchd started it as, in place (ADR-0063):
    /// every terminal keeps its shell, job and screen; agents and connections start again.
    /// Replies `ok` before it stops. Local clients only.
    ServerReexec {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
    },
    /// Run the version a deploy staged on this host: its own restart step moves `current` to it,
    /// re-executes wheeld in place (every client hears `stopping` first) and rolls back when the
    /// new version does not answer within 30 s. Replies `ok` once the step has started, before it
    /// stops wheeld; refused on a host with no staged version beside wheeld (a Mac, whose app
    /// restarts its own). Local clients only, an ssh tunnel's included.
    ServerUpdate {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
    },
    /// Ask only what the daemon offers (ADR-0050): its protocol, compatibility level and ops, as
    /// `status` carries them, without the state `status` gathers. A client checks it can talk to
    /// the daemon with this.
    Hello {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
    },
    /// Start a shell. The daemon replies with `term_opened`; it does not attach the caller.
    TermOpen {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        cols: u16,
        rows: u16,
    },
    /// This connection no longer shows a terminal: the size it asked for with `term_resize` is let
    /// go. The terminal keeps running; its stream (`GET /term/<id>`) closes on its own.
    TermDetach { id: String },
    /// End a terminal opened with `term_open`: hang up its shell and forget it. A pane's terminal
    /// ends with its pane, so closing one here is refused.
    TermClose {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        id: String,
    },
    /// Stream an agent's conversation to this connection: `agent_attached` carries the
    /// transcript so far, then `agent` events follow live. `agent` is the name an agent pane
    /// carries, or the pane's id. Attaching again replaces the earlier stream.
    AgentAttach {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
    },
    /// Stop streaming an agent to this connection. The agent keeps running.
    AgentDetach { agent: String },
    /// Show a toast on every client attached now (`toast`): a message the person can read, copy and
    /// close, in the colour of its level. The daemon keeps nothing: a client that attaches later
    /// does not see it. `id` names it, and a second `notify` with the same id replaces the first.
    /// It has only the `buttons` named here; `pane` says which pane Focus and Close act on.
    Notify {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        id: String,
        level: NoticeLevel,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        buttons: Vec<ToastButton>,
    },
    /// Run a toast button's command, sent by the client it was clicked in: `/bin/sh -c command` in
    /// `dir` (the home folder when absent), as from `pane`. `label` is the button's, for the log.
    /// Answered when the command ends, `ok` or an `error` carrying its last line.
    ToastRun {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        label: String,
        command: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
    },
    /// Take the toast `id` down on every attached client (`toast_clear`); an unknown id is not an error.
    NotifyClear {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        id: String,
    },
    /// Take down the notice shown over an agent (`agent_notice`); every client sees it go.
    AgentNoticeDismiss {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
    },
    /// Read every Claude login's usage now, whatever the age of the last reading (a 429's wait
    /// still holds the call back), and reply `usage`.
    Usage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        /// Read only when the last attempt is older than the reading interval, instead of reading
        /// now. A client that refreshes on a timer sets this; a refresh button leaves it off.
        #[serde(default)]
        due_only: bool,
    },
    /// Read the output a running background task of `agent` has written so far, its last 256 KB,
    /// and reply `task_output`. `task` is the task's id in the agent's footer.
    TaskOutput {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        task: String,
    },
    /// Stop the running background task `task` of `agent`, as the agent's own stop does. Replies
    /// `ok` once the agent took the request; the task leaves `tasks` for `finished` when it ends.
    TaskStop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        task: String,
    },
    /// Ask how remote clients reach this daemon. Replies `remote`.
    RemoteInfo {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
    },
    /// Make a pairing token: one that a phone presents once, within five minutes, to be given its
    /// own credential (ADR-0015). Replies `pairing`. Local clients only.
    PairingIssue {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
    },
    /// Drop one pairing token not yet used, so a code whose window or clipboard copy is gone
    /// stops working at once. Replies `ok` whether or not the token was still waiting.
    /// Local clients only.
    PairingCancel {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        token: String,
    },
    /// The paired devices. Replies `devices`. Local clients only.
    DeviceList {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
    },
    /// Forget a paired device: its credential stops working and its connections close.
    /// Local clients only.
    DeviceRevoke {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        id: String,
    },
    /// Let a revoked tailnet device back in. Local clients only.
    DeviceAllow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        id: String,
    },
    /// Turn the tailnet node on or off for the wheeld asked: it writes the key its own instance
    /// reads, `server.tailnet.enabled` or `server.<instance>.tailnet.enabled`. Local clients only.
    TailnetSet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        enabled: bool,
    },
    /// The phone's push token (Apple's device token, hex) for the notifications `wheeld` sends.
    /// Sent when the phone connects and whenever the token changes; the daemon keeps it with the
    /// phone's credential. Paired devices only: a local client has no device to keep it with.
    PushRegister {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        token: String,
    },
    /// A Live Activity push token of the phone's (hex). With no `session` it is the push-to-start
    /// token wheeld starts a session's Live Activity with; with one it is the token of that
    /// session's running Live Activity, which wheeld updates and ends it through. Paired devices
    /// only.
    ActivityRegister {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        token: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
    /// Send every registered phone a test notification for `event` (`needs_you`, `failed` or
    /// `turn_done`), whether or not `push.events` lists it. Replies `ok`, or an error saying why
    /// nothing was sent. Local clients only.
    PushTest {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        event: String,
    },
    /// Send every registered phone a notification with these words, through Apple Push, whatever
    /// `push.events` lists; `pane` is the pane a tap opens. Replies `ok`, or an error saying why
    /// nothing was sent. Local clients only.
    PushSend {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        title: String,
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
    },
    /// Give an agent a message. Replies `agent_queued` with the message's turn id; the turn
    /// streams as `agent` events carrying that id.
    /// In a Codex or pi agent, `/clear` or `/new` alone starts a new conversation as
    /// `agent_conversation_new` does and replies `conversation`; Claude Code takes `/clear` itself.
    AgentSend {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        text: String,
    },
    /// Give the coding agent in terminal pane `agent` a message once the person has nothing half
    /// typed there: held from their first key until Return sends it or they delete it, and while
    /// the agent waits on them. Replies `agent_typed` when it is in, or an error when no coding
    /// agent runs there (any more). Dropped, with nothing typed, when this connection closes first.
    AgentSendHeld {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        text: String,
    },
    /// Put a card in an agent's transcript: `pane`, an id in any space, or `artifact`, a name
    /// looked for in the agent's space's project and then the machine's. Exactly one is set. The
    /// card arrives as a `card` agent event, in the turn running or between turns. Replies `ok`;
    /// fails naming the pane or artifact that does not exist. `PROTOCOL_VERSION` 43.
    AgentCard {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artifact: Option<String>,
    },
    /// Read or change the steps an agent lists for its work, whatever its harness. With no
    /// `change` nothing is posted. A change arrives as a `plan` agent event holding the whole
    /// list, in the turn running or between turns. Replies `agent_steps` with the list as it now
    /// is; fails on a blank step, a list too long, or moving on in a list that is not there.
    AgentSteps {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change: Option<StepsChange>,
    },
    /// Wait until an agent is ready, up to `timeout_secs`. Replies `agent_waited`, whose
    /// `ready` is false when the time ran out first; an error when the agent gave up.
    AgentWait {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        timeout_secs: f64,
    },
    /// Follow every agent event of this wheeld, needing no pane: replies `ok`, then sends one
    /// `agent_events_line` under the same `req` for each event a `[[hook]]` would be told
    /// about, and `agent_events_missed` when this connection fell behind and some were dropped.
    /// The stream lasts as long as the connection.
    AgentEventsFollow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
    },
    /// Save `value` (JSON) under `key` for `plugin` in a scope: `pane`, `space` or `folder` with
    /// `scope_id` the pane id, space id or folder path, or `plugin` (its id is the plugin's, so
    /// `scope_id` is left out). A write replaces the value the key held; nothing keeps the old one.
    /// `secret` keeps the value from every pane and every client op: `store_get` and `store_list`
    /// send it with a null value. `delete_after_secs` deletes it that many seconds from now.
    /// Replies `ok`; a refusal names the plugin, scope and key.
    StorePut {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        plugin: String,
        scope: StoreScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope_id: Option<String>,
        key: String,
        value: serde_json::Value,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        secret: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delete_after_secs: Option<u64>,
    },
    /// The value `plugin` saved under `key` in a scope. Replies `store_value`, with no entry when
    /// none is saved or it is past its delete-after time.
    StoreGet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        plugin: String,
        scope: StoreScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope_id: Option<String>,
        key: String,
    },
    /// The values `plugin` saved in a scope whose keys start with `prefix` (every key when empty),
    /// newest first, `limit` at a time (50 when absent, at most 500). Replies `store_values`; its
    /// `cursor`, sent back here, gives the next page.
    StoreList {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        plugin: String,
        scope: StoreScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope_id: Option<String>,
        #[serde(default)]
        prefix: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
    },
    /// Delete the value `plugin` saved under `key` in a scope. Replies `store_deleted`.
    StoreDelete {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        plugin: String,
        scope: StoreScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope_id: Option<String>,
        key: String,
    },
    /// How many values the store holds, and their bytes, for each plugin, scope and scope id
    /// (only `plugin`'s when given). Replies `store_usage`.
    StoreUsage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plugin: Option<String>,
    },
    /// Take the lease named `key` (`voice`: the one client talking to an agent): this connection holds it
    /// until it releases it or closes, and another connection's claim takes it over. Replies `lease_claimed`
    /// naming this connection, and every connection gets `lease`.
    LeaseClaim {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        key: String,
        /// A secret of the claimer's choosing, which `lease_reclaim` names after a dropped link.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
    /// `lease_claim` that never takes a lease from another: it succeeds only when `key` is free, or
    /// still held by a connection that claimed it with `token`, as this client's dropped one did.
    /// Replies `lease_claimed`, else fails.
    LeaseReclaim {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        key: String,
        token: String,
    },
    /// Give up the lease named `key`. Fails when this connection does not hold it.
    LeaseRelease {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        key: String,
    },
    /// Name the agent voice mode talks to (an agent or an agent pane), or none to clear it. wheeld then
    /// runs a voice agent that speaks for it, streamed to this connection as `voice_said`, and each turn
    /// of the agent carries the voice line as hidden context (ADR-0055, ADR-0059). Refused unless this
    /// connection holds a `voice` lease, and for an agent whose harness has no voice mode; cleared
    /// when the lease leaves this connection or the agent ends. Replies `ok`.
    AgentVoice {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
    },
    /// The person stopped what was being read to them about `agent`'s answer before it was all
    /// read; `heard` is the last full sentence read, empty when none was. The voiced agent's next turn
    /// carries it as hidden context, once (ADR-0055). Refused unless this connection holds the
    /// `voice` lease and named `agent`. Replies `ok`.
    AgentVoiceHeard {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        #[serde(default)]
        heard: String,
    },
    /// Stop an agent's current turn. Queued messages are left alone: taking one back is
    /// `agent_unsend`.
    AgentCancel {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
    },
    /// Take back the message queued as `turn`, as long as the agent has not answered it: a message
    /// still waiting in the queue just leaves it; the one running is interrupted if it has produced
    /// no event yet. Either way its `user` event leaves the transcript (`retract` tells attached
    /// clients). Fails once the agent has answered it.
    AgentUnsend {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        turn: u64,
    },
    /// Run the message queued as `turn` now instead of when the running turn ends: the turn
    /// running is interrupted and the message goes ahead of the rest of the queue. Fails when the
    /// message is not waiting in the queue.
    AgentSendNow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        turn: u64,
    },
    /// Take back every message still waiting in the queue; the running turn is untouched. Fails
    /// when none waits.
    AgentClearQueue {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
    },
    /// Answer a waiting permission request. `choice` is one of the request's option ids, or
    /// `allow` / `deny` for its first allow-once / reject-once option. The first answer wins.
    PermAnswer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        id: String,
        choice: String,
    },
    /// With a `req`, the daemon replies `ok` once the terminal has the new size.
    TermResize {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        id: String,
        cols: u16,
        rows: u16,
    },
    /// Make a space holding one empty pane in `cwd`. `name` defaults to the last component of
    /// `cwd`, and to `Space N` when none is given. `focus` asks every client to show it
    /// (`space_focused`); the daemon keeps no space as the active one. Replies `created` with the space id.
    SpaceCreate {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        /// The directory of the space's first pane: an absolute path to a directory. Home on
        /// wheeld's machine when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Ask every client to show the new space.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        focus: bool,
        /// The pane making the space: the space joins that pane's session (ADR-0021) unless
        /// `session` names one. A pane that no longer exists is ignored.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        /// The session to join, by id or name; it wins over `pane`. With neither, the space
        /// joins the first session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
    /// Make a session named `name` (ADR-0021). With `dir` it starts with one space at that folder
    /// holding one empty pane (`~` is wheeld's home, which also stands in for a folder that is
    /// gone); without, it is empty, for a space about to be moved in. Replies `created` with the
    /// session id.
    SessionNew {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
    },
    /// Which of `panes` would stop a running process if closed: a terminal whose shell has a
    /// program in the foreground or a job of its own, or an agent pane whose agent's process is
    /// alive. Replies `panes_running`.
    PaneRunning {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        panes: Vec<String>,
    },
    /// Mark every pane of a space seen: a finished turn reads idle.
    SpaceRead {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        space: String,
    },
    /// Whether a space sends pushes: `on: false` mutes every pane in it, now and later.
    SpacePush {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        space: String,
        on: bool,
    },
    /// Name a session, by id or current name. An empty name is refused.
    SessionRename {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        session: String,
        name: String,
    },
    /// Close a session, by id or name: closes every space in it and every pane in those.
    SessionClose {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        session: String,
    },
    /// Put a session at position `index` (0 is first) among the sessions.
    SessionReorder {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        session: String,
        index: usize,
    },
    /// Move a space into a session, to `index` among that session's spaces (the end when none).
    /// Nothing in the space stops. A space stays in exactly one session.
    SessionMove {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        space: String,
        session: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
    },
    /// The directories spaces were made for, newest first. Replies `dir_recent`.
    DirRecent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
    },
    /// The immediate subfolders of `path` on the daemon's machine, sorted by name; `~` and `~/…`
    /// start at the daemon user's home. Replies `dir_list`, whose `error` says why a folder could
    /// not be listed. Hidden folders are left out unless the last component of `path` is hidden.
    DirList {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        path: String,
    },
    /// Whether a file is there, and word when that changes: `path` and `cwd` read as `file_peek`
    /// reads them. Replies `file_peek` with no lines; while this connection lasts, wheeld then
    /// sends `file_changed` each time a file that was found goes, comes back or resolves elsewhere.
    /// A file that is not found is not watched.
    FileWatch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    /// The entries of `path`, a folder under Files pane `pane`'s folder (`""` for that folder
    /// itself), with kind, size and modified time, folders first and each group sorted by name.
    /// An entry whose real path, symlinks followed, lands outside the pane's folder is left out.
    /// Replies `fs_list`, whose `error` says why a folder could not be listed; a path that lands
    /// outside the pane's folder is refused.
    FsList {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        #[serde(default)]
        path: String,
    },
    /// Watch Files pane `pane`'s folder: replies `ok`, then sends `fs_changed` for every change
    /// under it (in it alone, for a one-file pane) while this connection lasts and the pane shows
    /// that folder. Asking again for the
    /// same pane on the same folder changes nothing; after the pane moves to another folder it
    /// watches the new one in place of the old.
    FsWatch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
    },
    /// Make Files pane `pane` show the folder `path` (absolute, `~`, or read against the folder it
    /// shows now) as its root, with no file open. Replies `ok`, or an error when the path is not
    /// there, is not a folder, or the pane is not a Files pane or holds unsaved edits a client
    /// reported (`panes_dirty`). The root is part of the pane, so it survives a restart.
    FsSetRoot {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        path: String,
    },
    /// The lines of a file on the daemon's machine around `line` (the first lines without one),
    /// `context` lines each side of it (5 when absent, 200 at most; 0 with no `line` reads nothing
    /// and only says whether the file is there). Only the first 2 MB of a file are read. `~` starts at the daemon
    /// user's home; a relative `path` is read against `cwd`, and a relative path with no `cwd` is
    /// not found. Replies `file_peek`; a file that does not exist is `found: false`, not an error.
    FilePeek {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<u32>,
    },
    /// A Mermaid diagram laid out in `palette` and drawn as PNG at `scale` pixels per point (1 to
    /// 4), for a client that cannot lay one out itself (a phone: the layout measures labels with
    /// the Mac's fonts). Replies `diagram`, with the picture and its natural size in points, or
    /// `error` saying why the source did not lay out.
    Diagram {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        source: String,
        palette: DiagramPalette,
        scale: f32,
    },
    /// A reply's SVG picture drawn as PNG at `scale` pixels per point (1 to 4), for a client with
    /// no SVG decoder (a phone). No image the SVG names is loaded. Replies `diagram`, with the
    /// picture and its natural size in points, or `error` saying why it did not draw.
    SvgImage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        svg: String,
        scale: f32,
    },
    /// Split `pane`, putting a new pane on its `dir` side that shows `url` in a browser pane, the
    /// artifact `artifact` in a web pane, or `files` in a Files pane. Give one. Replies `created` with the new pane's id.
    PaneOpen {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        /// A Files pane showing this folder or file instead (a relative path is read against
        /// `pane`'s directory). Given alone, with no `url` and no `artifact`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        files: Option<FilesPath>,
        /// A clicked file link, with `files` naming a file: show it in the one-file Files pane
        /// already right of `pane` when that holds no unsaved edits, and reply its id; open what a
        /// Files pane cannot show (a folder, a missing file) in a browser pane. `PROTOCOL_VERSION` 59.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reuse: bool,
        /// The side of `pane` the new pane goes on. With none and no `site`, `panes.placement`
        /// chooses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<Dir>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        /// For a browser pane only: its home, which the Mac's and the phone's browsers open at.
        /// Without one, the page `url` names is the home. `PROTOCOL_VERSION` 48.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        home: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artifact: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<ArtifactScope>,
        /// Ask every client to show the new pane (`space_focused`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        focus: bool,
        /// Create the pane popped out or backgrounded instead of beside `pane`, as `pane_split`'s
        /// `site` does. Incompatible with `dir`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        site: Option<PaneSite>,
    },
    /// Run `command` in a new terminal pane split right of `pane`, in the space's directory. Replies
    /// `created` with the new pane's id.
    PaneRun {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        command: String,
        /// Ask every client to show the new pane (`space_focused`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        focus: bool,
        /// Create the pane popped out or backgrounded instead of right of `pane`, as
        /// `pane_split`'s `site` does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        site: Option<PaneSite>,
        /// Run `command` as the pane's process in place of a shell (ADR-0078): the pane keeps its
        /// output when the process ends, `pane_exit` says how it ended, and a restart of wheeld
        /// never runs it again.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        exec: bool,
    },
    /// How terminal pane `pane`'s process ended, or that it still runs, or that the pane is gone.
    /// With `wait_ms`, wait that long for it to end first. Replies `pane_exit`.
    PaneExit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wait_ms: Option<u64>,
    },
    /// The folders `agent` ("claude", "codex" or "pi") could run with as its home on the daemon's
    /// machine, each with what is in it, and with `path` what that one folder is (an empty `path`
    /// asks about the agent's own default). Replies `agent_homes`.
    AgentHomes {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// The folders a person can start browsing for a space from: the `spaces.roots` setting,
    /// resolved to absolute paths. Replies `dir_roots`.
    DirRoots {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
    },
    /// Name a space. Every client is told the new name through the layout broadcast; the name is
    /// saved with the layout. An empty name is refused.
    SpaceRename {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        space: String,
        name: String,
    },
    /// Close a space and every pane in it; their terminals are killed. With `if_empty`, only
    /// while the space holds one empty pane.
    SpaceClose {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        id: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        if_empty: bool,
    },
    /// Ask every client to show a space, or a pane in it (`space_focused`). The daemon keeps no
    /// view of its own: each client shows what it likes and reports it with `view`. Give one.
    Focus {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
    },
    /// Split a pane, putting a new empty pane on the `dir` side of it. With no `dir` the daemon
    /// places the new pane by the `panes.placement` setting. Replies `created` with the new
    /// pane's id, and `placed_by` naming the strategy when it chose the side.
    PaneSplit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<Dir>,
        /// Ask every client to show the new pane (`space_focused`). Without it no client's view
        /// changes.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        focus: bool,
        /// Create the new pane popped out or backgrounded instead of beside `pane`: `popped`
        /// makes it a new popped tree, `backgrounded` puts it in the tray. Incompatible with
        /// `dir`. `grid` and none split as before, in the tree that holds `pane`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        site: Option<PaneSite>,
    },
    /// Put a pane in the grid, in a popped tree of its own, or in the tray. It keeps its id, its
    /// process and its scrollback. To the grid it goes where `panes.placement` puts a split with
    /// no side. A popped pane sent to `popped` leaves its tree for one of its own.
    PaneSetSite {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        site: PaneSite,
    },
    /// Move a popped pane's floating window: every pane of its popped tree takes `frame`
    /// ([`SpaceInfo::frames`]). Refused for a pane in the grid or the tray.
    PaneSetFrame {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        frame: PaneFrame,
    },
    /// Swap the places of two panes in one space. Each keeps running; only the layout changes.
    PaneSwap {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        with: String,
    },
    /// Move a pane, in its space or to another, keeping its id, its process and its scrollback.
    /// The split it left collapses; a space left with no pane closes, and a target space whose
    /// only pane is empty loses that empty pane.
    PaneMove {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        to: MoveTarget,
    },
    /// Make a mirror of `source` in `space`: a pane that draws the source's live content and holds
    /// only its id. It takes the space's lone empty pane, else goes where `panes.placement` puts a
    /// split of the space's last grid pane. `source` must not be a mirror; it may be in any space
    /// of any session. Replies `created` with the mirror's id.
    PaneMirror {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        source: String,
        space: String,
    },
    /// Close a pane, killing its terminal. A space that loses its last pane closes, and with it a
    /// session left with no space (the only session stays); a grid emptied while panes are popped
    /// out or backgrounded gets one new empty pane.
    PaneClose {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        /// Close a Files pane even though a client reported unsaved edits in it (`panes_dirty`).
        /// Without it, such a close fails naming the pane.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        force: bool,
    },
    /// The Files panes this connection holds unsaved edits in, as a whole list that replaces the
    /// connection's last one and ends with the connection. `pane_close` without `force` refuses a
    /// pane any connection lists, because wheeld holds no editor text and cannot ask.
    PanesDirty {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        panes: Vec<String>,
    },
    /// Change what a pane shows. The old content goes (a terminal is killed, an agent
    /// ended); `terminal` starts a shell in the space's directory; `web` shows the artifact named by `artifact`
    /// (required for `web` and refused for the others) in `scope`, or, with no `scope`, in the
    /// first of `project` and `machine` that has an entry by that name.
    PaneSetKind {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        kind: NewPaneKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artifact: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<ArtifactScope>,
        /// For `browser` only: the page to open. Without one, the `browser.homepage` setting as it
        /// resolves for the pane's space.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        /// For `browser` only: the pane's home, which the Mac's and the phone's browsers open at.
        /// Without one, the page `url` names (or the `browser.homepage` setting) is the home.
        /// `PROTOCOL_VERSION` 48.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        home: Option<String>,
        /// For `plugin` only, and required there: the plugin's id and the id of its `[[pane]]`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plugin: Option<PluginPaneRef>,
        /// For `files` only, and required there: the folder or the one file the pane shows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        files: Option<FilesPath>,
    },
    /// Show the Claude Code, Codex or pi conversation a pane holds the other way: `agent` turns a
    /// terminal running the agent into an agent pane on that conversation, `terminal` turns an
    /// agent pane into a terminal running `claude --resume`, `codex resume` or `pi --session` on its
    /// conversation. One process drives a conversation at a time: the other view's process is
    /// stopped before the new one opens it, and a switch while a turn is running is refused. With
    /// no `to`, nothing changes. Replies `pane_view` with the view the pane is in and the
    /// conversation it shows.
    PaneView {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<PaneView>,
    },
    /// What `pane` is: its kind and the fields a person copies from it, built by the daemon so
    /// every client and `wheel pane info` show the same values. `pane` is a pane id, or an agent
    /// pane's agent name. Replies `pane_info`.
    PaneInfo {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
    },
    /// Every process running under `space`'s panes: each terminal's shell descendants and each
    /// agent's process tree. Replies `procs`.
    SpaceProcs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        space: String,
    },
    /// Have `space`'s processes sent as `procs_sample` every couple of seconds from now on, in
    /// place of any space this connection watched before; no `space` stops them. One sampling serves
    /// every connection watching, however many there are.
    ProcsWatch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
    },
    /// Ask process `pid` to quit (SIGTERM, or SIGKILL with `force`). Only a pid `space_procs`
    /// lists for `space` is accepted. Replies `ok`.
    ProcStop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        space: String,
        pid: u32,
        #[serde(default)]
        force: bool,
    },
    /// Start a terminal or an agent in a pane, in its space's directory (an agent in `dir` when
    /// given); whatever the pane showed goes. An agent runs the daemon's agent command and takes `message` as its first message;
    /// the reply waits until the agent is ready or has given up, and is an error when it could
    /// not start. Replies `started`.
    PaneStart {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        kind: StartKind,
        /// For `agent` only: its first message.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        /// For `agent` only: the agent to run, by name; the `agent.default` setting without one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        /// For `agent` only: the model to run, in the agent's own words (`sonnet`, a full model
        /// id); the agent's own default without one. A name the agent can check against its model
        /// list fails the start; Claude's full `claude-…` ids and pi's models are the agent's to
        /// refuse at the first turn.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// For `agent` only: the permission mode to start in, in the agent's own terms (Claude
        /// Code's `--permission-mode`, Codex's approval policy). Refused, naming the valid ones,
        /// when the agent has no such mode.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        permission_mode: Option<String>,
        /// For a `codex` agent only: its sandbox (`read-only`, `workspace-write`,
        /// `danger-full-access`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sandbox: Option<String>,
        /// The directory the pane starts in, an absolute path to an existing directory (a git
        /// worktree, say); the directory the pane already holds without one. The pane keeps it: a
        /// restart, `agent conversations` and `status` use it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
    },
    /// A client reports what its copy of a browser pane's page wrote to its console: `entries`,
    /// oldest first. With `reset`, that copy was just loaded, so the daemon drops what it kept for
    /// it before it appends `entries`. The daemon keeps the Mac's copy and the phone's apart and
    /// tells them by the connection: the kind its `render_offer` named. Refused from a connection
    /// that made no offer, and for a pane that is not a browser pane.
    PaneConsole {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        #[serde(default)]
        reset: bool,
        #[serde(default)]
        entries: Vec<ConsoleEntry>,
    },
    /// Ask for the console messages the daemon kept for a browser pane since its last page load,
    /// only those after `since` (unix ms) when it is given. Replies `console`.
    PaneConsoleRead {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<u64>,
        /// Whose copy of the page: `mac` (the default) or `phone`, the page a phone draws itself.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<String>,
    },
    /// The coding agent in a terminal pane says what it is doing, through the hooks Wheel's
    /// wrappers add to that one launch. The pane shows it as its status while the agent runs there
    /// and drops it when the agent is no longer the pane's foreground process. Refused for a pane
    /// that is not a terminal.
    PaneReport {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        status: ReportedStatus,
        /// What a `needs_you` agent waits on, in words; ignored for any other status.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// The coding agent in a terminal pane says how full its context window is, in the agent's
    /// own figures: Claude Code's status-line input, or pi's context usage. The pane shows it
    /// while the agent runs there. Refused for a pane that is not a terminal.
    PaneReportContext {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        context: ContextUse,
    },
    /// An agent says what its pane is working on. Replaces the pane's declaration; no items, no
    /// stage and no note clears it. Works for a pane of any kind.
    WorkSet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        #[serde(default)]
        items: Vec<WorkItem>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stage: Option<WorkStage>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Whether a pane sends pushes of its own (`needs_you`, `failed`, `turn_done`): `on: false`
    /// makes it quiet. Saved with the pane, kept when it moves or changes kind. A `push_send`
    /// naming the pane still sends.
    PanePush {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        on: bool,
    },
    /// Pin a pane, or with `on` false unpin it. A client keeps the page of a pinned web, browser
    /// or plugin pane loaded while no window shows it, a backgrounded pane's included; the page
    /// is hidden, so it runs on only while it plays sound. Saved with the pane, kept when it moves
    /// or changes kind.
    PanePin {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        on: bool,
    },
    /// Name a pane. Every client is told through the layout broadcast; the name is saved with the
    /// pane. An empty name clears it, and the pane reads its title or its kind again.
    PaneRename {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        name: String,
    },
    /// Claude Code in a terminal pane says which conversation it is in now. Its `SessionStart`
    /// hook sends this at launch and again after `/clear`, `/resume` and `/compact`, none of which
    /// restarts the process. The pane saves that conversation as its conversation. Refused for
    /// a pane that is not a terminal.
    PaneReportConversation {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        conversation: String,
        /// The reporter's process id. The daemon takes the report only from a hook run by the
        /// Claude Code in the terminal's foreground, not from one run by a Claude Code that a
        /// tool in that pane started.
        pid: u32,
    },
    /// Read what a person typed into a browser pane's address field with [`page_typed`]:
    /// `example.com`, `~/notes.html` and a full URL all name a page. wheeld moves no browser and
    /// saves nothing. Replies `opened` with the page, so the client that asked goes there itself
    /// in its own browser. With `on` (`mac` or `phone`) wheeld also asks that one browser to go
    /// there, over the same `inspect_pane` an agent's `eval` uses (action `open`, the page as
    /// `arg`), and replies `opened` once it has; with no phone attached that fails with "the
    /// phone is not attached". Refused, with what is wrong with the text, when it names no page a
    /// pane may open. `PROTOCOL_VERSION` 47.
    PaneBrowserOpen {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        text: String,
        /// Which browser moves: `mac` or `phone`. Absent, none is asked and the asking client goes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<String>,
    },
    /// Read or set a browser pane's home: the page its Mac and phone browsers open at, held in the
    /// layout as the pane's `url`. Without `url`, replies `pane_home` with the home. With `url`,
    /// read as `page_typed` reads an address field and refused when it names no page a pane may
    /// open, wheeld sets the home, saves it with the layout and logs which client set it; it
    /// moves no browser. Refused for a pane that is not a browser pane. `PROTOCOL_VERSION` 48.
    PaneHome {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    /// Start `pane` again on what it is on, and reply `ok` (`agent_queued` for a queued agent
    /// reload, below). An agent pane's agent ends and a new
    /// one, under a new name the layout carries, starts on the same conversation, model, mode and
    /// permissions, with its home asked of the login shell again unless the pane picked one. Asked
    /// while a turn runs or a message waits, the agent's reload waits in its queue instead, as a
    /// `reload` event under a turn of its own, and the reply is `agent_queued` naming that turn;
    /// when its turn comes the agent starts again, and the messages still queued go to the new
    /// agent. A terminal pane's shell ends and a new one starts in the directory the shell was last in, resuming the Claude Code, Codex or pi conversation it ran.
    /// A web, browser or plugin pane gets `pane_reload` sent to every client, and a web pane's
    /// artifact runs its refresh command. An empty pane is left as it is. `PROTOCOL_VERSION` 51.
    ///
    /// `set` and `unset` change the environment of an agent or terminal pane's new process: each
    /// `set` value is picked and saved on the pane, each `unset` name drops a saved value so the
    /// login shell decides it again. Any other kind of pane refuses them. When an agent's home
    /// variable (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `PI_CODING_AGENT_DIR`) changes, its
    /// conversation's file is carried to the same place in the new home first: resumed where it is
    /// already the same file, copied where none is, replaced where the one there is an earlier copy,
    /// and the reload refused, naming both files, where the one there has turns the pane's lacks.
    /// `PROTOCOL_VERSION` 52.
    PaneReload {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        set: std::collections::BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        unset: Vec<String>,
    },
    /// Write a PNG of what a client draws for `pane` to `path` on the daemon's machine. The daemon
    /// asks a connected client that offered rendering (`render_offer`) and showed the pane, waits
    /// for its image, writes the file whole, and replies `pane_shot` once it is complete. An error
    /// says why: no client connected that renders, or none shows that pane. `path` must be
    /// absolute.
    PaneShot {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        path: String,
        /// Which client draws it: `mac` (the default) or `phone`, by the kind each `render_offer`
        /// named.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<String>,
        /// Draw the pane's whole scrollable content as one tall image, not the part in view.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        full: bool,
    },
    /// Draw `pane` in wheeld itself, with no client, and reply `pane_rendered` naming the
    /// PNG on wheeld's machine, read with `GET /file`. `profile` is `phone`, `tablet`, `desktop`
    /// (the default) or `custom`; it sets the size in points, the device pixels per point and the
    /// part of the screen the system covers, and `width`, `height` and `scale` replace any of them
    /// (`custom` needs `width` and `height`). A web, browser or plugin-page pane is drawn by a
    /// headless Chromium on wheeld's machine (ADR-0081), a browser pane at its home, after at
    /// least `wait` seconds (0 to 60); a plugin script pane by wheeld's own renderer (ADR-0076).
    /// A pane kind wheeld cannot draw fails with
    /// "not renderable headlessly: <why>"; a machine with no renderer fails with
    /// "no renderer: <why>".
    PaneRender {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wait: Option<f32>,
    },
    /// What plugin pane `pane` renders from: every feed its script reads, with its params and
    /// value, and any other a connection is reading for the pane now. wheeld runs the script
    /// itself, so no client has to be attached. Replies `pane_data`.
    PaneData {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
    },
    /// Run JavaScript in the page of browser pane `pane` (`action` `eval`, `arg` the script; the reply
    /// `inspected` text is the result as JSON), read its HTML (`action` `dom`, `arg` an optional CSS
    /// selector; the reply is the document's HTML, or the outer HTML of each match, one per line
    /// break), or write a PNG of the first element `arg` matches to `path` (`action` `shot`). The
    /// daemon asks a client that offered rendering and shows the pane, as it does for `pane_shot`.
    /// A thrown error or an unmatched selector fails with its message. Replies `inspected` for
    /// `eval` and `dom`, `pane_shot` for `shot`. `req` is optional; without it nothing is sent
    /// back. For `shot`, `path` must be absolute.
    ///
    /// `action` `record` films the pane: `arg` is the number of seconds (1 to 60), the client takes
    /// the web view's own snapshots for that long, and the daemon writes them as an MP4 movie
    /// to `path` (absolute). Replies `pane_recorded`. `record-composite` films the page's layers as
    /// the compositor draws them instead, and `composite` writes one such picture as a PNG to
    /// `path` (replies `pane_shot`). The client holds the page visible while it pictures it.
    ///
    /// `action` `open` sends that client's browser to the page `arg` names (the CLI's
    /// `wheel pane page` sends it after `pane_browser_open` resolves the text); the reply
    /// `inspected` text is empty.
    ///
    /// `action` `where` takes no `arg`: the browser answers `inspected` with the JSON
    /// `{"url": …, "title": …}` of the page it is on, and wheeld waits 3 seconds for it. The CLI's
    /// `wheel pane where` prints them; `wheel pane info` asks every attached browser. `PROTOCOL_VERSION` 49.
    PaneInspect {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arg: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// Which client runs it: `mac` (the default) or `phone`, a connection whose `render_offer`
        /// named it a phone. With no phone attached the request fails with "the phone is not
        /// attached".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<String>,
    },
    /// This connection can draw any pane it shows as a PNG, so the daemon may send it
    /// `render_pane`. Sent once after connecting; it lasts until the connection closes. `kind`
    /// says which app it is: a pane shot goes to a `mac` offer unless it asks `--on phone`.
    RenderOffer { kind: ClientKind },
    /// The answer to `inspect_pane` `id` for `eval` and `dom`: the text the page produced.
    Inspected { id: u64, text: String },
    /// The answer to `render_pane` `id` when this client cannot draw the pane: it does not show it,
    /// or the drawing failed. `message` says which.
    RenderRefused { id: u64, message: String },
    /// This connection can send a live feed of a pane it shows and apply input to it, so the
    /// daemon may send it `feed_start`. Sent once after connecting.
    FeedOffer {},
    /// `feed_offer` from the iPhone app: it sends its own copy of a pane, to the watchers of
    /// `/feed/<pane>/phone`, and takes no input. An op of its own, so a phone never offers to a
    /// `wheeld` that would take it for the Mac.
    FeedOfferPhone {},
    /// Feed `id` is over: the client cannot send it, or the person stopped it. `message` says why.
    FeedEnded { id: u64, message: String },
    /// The answer to `feed_input` number `input` of feed `id`; `error` when the events were not applied.
    FeedInputDone {
        id: u64,
        input: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// This connection is the Mac app, which owns the windows (ADR-0014): the daemon may send it
    /// `window_request`. Sent once after connecting; it lasts until the connection closes.
    WindowOffer {},
    /// Run a window command on the attached Mac app and reply `window_reply` with what it
    /// answered. Fails with "no Mac app attached" when no connection sent `window_offer`.
    Window {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(flatten)]
        command: WindowCommand,
    },
    /// The answer to `window_request` `id`: `data` when it worked, `error` when it did not.
    WindowAnswer {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// A client reports what one of its windows shows (ADR-0022): the session, space and pane.
    /// The daemon keeps it per connection and window for `client_ls`, and drops it when the
    /// connection closes; it never sends it to another client. With no `session`, `space` and
    /// `pane` the window is gone and its entry is dropped.
    View {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        /// Names the window within this connection: a Mac window's id, or `phone`.
        window: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
    },
    /// Every attached client's view. Replies `clients`.
    ClientLs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
    },
    /// Set the folder empty pane `pane` is about to open in: `dir` is an absolute path or `~/..` to
    /// an existing folder. The folder goes to the top of the recent list, and a space nobody renamed
    /// follows its first pane's folder. Refused for a pane that is not empty.
    PaneSetDir {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        dir: String,
    },
    /// Move `pane`, whatever it shows, to the folder `dir`, given as `pane_set_dir`'s. A terminal at
    /// its prompt is sent `cd`; a terminal running something and an agent pane are ended and started
    /// again there, so a client asks first (`pane_running`); an empty pane only keeps it.
    PaneChangeDir {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        dir: String,
        /// End what the pane runs: the person said yes. Without it a running pane is refused.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        force: bool,
    },
    /// Give every pane of a space's grid and popped-out windows an even share, letting go of
    /// their placed dividers.
    SpaceEqualize {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        space: String,
    },
    /// Set how much of a split its first child takes, from 0.1 to 0.9, and keep its divider
    /// there as panes open and close.
    SplitRatio {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        split: String,
        ratio: f64,
    },
    /// Make an artifact: a folder holding a starter `index.html`, and its entry in the scope's
    /// `wheel.toml`. `scope` defaults to `project`. Refused when the scope already has an entry of
    /// that name or the folder is already there. Replies `artifact`.
    ArtifactNew {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<ArtifactScope>,
        /// Whose directory the `project` root sits under; required unless the caller names it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        /// The pane the request is about: its folder's project holds the entry, ahead of `space`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        /// The folder to make, as an absolute path. With none, the scope's default: the space's
        /// `.wheel/artifacts/<name>`, or the instance directory's `artifacts/<name>`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// Delete the artifact when this agent pane's agent ends. Only an artifact in the
        /// scope's default folder can be deleted, so a `path` with this is refused.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ends_with_pane: Option<String>,
        /// Delete the artifact this many seconds after it is made. Refused with a `path`, as
        /// `ends_with_pane` is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expires_in: Option<u64>,
        /// Make a post instead: a folder holding only `files`, drawn by this artifact's page.
        /// Looked up as a bare name is; refused when it is missing or is itself a post.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        renderer: Option<String>,
        /// The files a post holds. With no starter page written; refused without `renderer`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<PostFile>,
        /// The agent pane a page's Send types its answer into.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to: Option<String>,
        /// An http(s) URL the daemon POSTs a page's Send to.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        webhook: Option<String>,
        /// One sentence saying what the page is for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        /// Register this page instead of making a folder: the entry carries `url` in place of
        /// `path`, and showing it in a pane opens a browser pane on it (the CLI flag is `--page`,
        /// since `--url` is the daemon's address). Refused with `path`, a
        /// lifetime, a post or a Send target.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        /// The pane the caller runs in (`WHEEL_PANE`): the agent in it is logged as the
        /// artifact's maker. Not checked: it says who asked, it grants nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    /// The title-row buttons `[[title.button]]` entries define for `space`, this machine's file
    /// merged with the space's by `id` (ADR-0037), each with the state its `state` command last
    /// printed. Replies `title_buttons`; a change is pushed as `title_buttons_changed`.
    TitleButtonLs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        space: String,
        /// The pane the buttons are for (the focused one): its folder's project holds the file.
        /// Without it, the space's first pane's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
    },
    /// The bookmarks `[[bookmarks]]` tables define for `pane`: this machine's `wheel.toml` then the
    /// pane's project's, a project entry with the same `url` replacing the machine's. Replies
    /// `bookmarks`; the files are read on every request.
    BookmarkLs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
    },
    /// A press of title-row button `id` in `space`: wheeld runs its `command` in the space's
    /// directory. Refused for an id with no command.
    TitleButtonPress {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        space: String,
        /// The pane the press is for: its project's button runs in that project's folder.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        id: String,
    },
    /// The groups a `[streams]` table names for `space`, project over machine, with each source,
    /// its problems and whether the group runs. Replies `streams`.
    StreamLs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
    },
    /// Start group `group` of `space`'s `[streams]`, or return the one already running. Replies
    /// `stream_started`.
    StreamStart {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        group: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
    },
    /// Stop group `group` of `space`, killing every source's process group. Replies `ok`.
    StreamStop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        group: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
    },
    /// The merged lines of group `group`, newest last: those emitted in the last `since_ms`, or
    /// every one held when it is unset. Replies `stream_lines`; with `follow`
    /// the daemon then sends a `stream_lines` under the same `req` for every line it emits, the
    /// last with `ended`.
    StreamTail {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        group: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        follow: bool,
    },
    /// Every one of wheel's own settings, resolved for `space` — the machine-wide view with none.
    /// Replies `settings`.
    SettingsLs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
    },
    /// Write one setting. With `machine`, into the machine-wide `wheel.toml`; otherwise into the
    /// `wheel.toml` of `space`'s directory, the machine's with none. Replies `settings`, and
    /// every connection is told as well. Refused when the key is not one wheel has, or the value
    /// is not one the key takes.
    SettingSet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        key: String,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        machine: bool,
    },
    /// A named copy of one area's settings in the machine-wide `wheel.toml`. `save` keeps the
    /// values in force there under `name`, `use` writes them back, `rm` drops them; `ls` needs
    /// neither `area` nor `name`. Replies `presets`, every one there then is, and a `use` also
    /// tells every connection the settings.
    Preset {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        action: PresetAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        area: Option<PresetArea>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        name: String,
    },
    /// Make sure the `wheel.toml` a client is about to open for editing exists: this machine's with
    /// `machine`, else the one in `space`'s directory, created empty when absent. The server makes
    /// it because the client holds no files (ADR-0020). Replies `ok`.
    SettingsFileEnsure {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        machine: bool,
    },
    /// The text every agent is given and the person's own guidance files: the fixed brief, the
    /// file for every agent and a file for each agent wheel has, each with its path and current
    /// text. With `agent`, also the text that agent is given: the brief, then the files that apply
    /// to it. Replies `guidance`; refused for an agent wheel does not have.
    GuidanceLs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
    },
    /// The path of the guidance file for every agent, or for `agent`, made empty when it is
    /// absent so a client can open it for editing. The server makes it because the client holds
    /// no files (ADR-0020). Replies `guidance_path`; refused for an agent wheel does not have.
    GuidancePath {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
    },
    /// Remove one setting from one file — the machine-wide `wheel.toml` with `machine`, else the
    /// one of `space`'s directory — so the layer below is in force. Removing a key the file does
    /// not set changes nothing and is not an error. Replies and tells every connection as
    /// `setting_set` does.
    SettingUnset {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        machine: bool,
    },
    /// Every plugin package a space can use (ADR-0041): its project's, this machine's and the
    /// built-ins, each read off disk. Replies `plugins`. `PROTOCOL_VERSION` 35.
    PluginLs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        /// The pane the list is for: its folder's project. Ahead of `space`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        /// A folder the list is for, ahead of `pane` and `space`: what an empty pane lists for the
        /// folder it is about to open in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
    },
    /// What the link `address` names, asked of the matching machine and built-in `[[link]]`
    /// providers in turn until one does not decline. `pane`, `space` or `dir` say where a relative address is read from. Replies
    /// `link_preview`; `card` is absent when no provider answers for the address.
    LinkPreview {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        address: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
    },
    /// What an agent needs to use plugin `plugin`: its panes with their descriptions and the
    /// actions its `[agent] actions` grant, each with the help its backend sent in `initialize`.
    /// The package resolves as `plugin_ls` resolves it (`dir`, else `pane`, else `space`); a
    /// package that grants actions has its backend started if it is not running. Replies
    /// `plugin_help`. `PROTOCOL_VERSION` 56.
    PluginHelp {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        plugin: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
    },
    /// The script the plugin pane or agent pane `pane` shows, read off disk now. Replies `plugin_source`.
    /// `pane` may be a view's address ([`ViewInfo::address`]) in place of a pane id, here and in
    /// `feed_subscribe`, `feed_unsubscribe`, `plugin_action`, `plugin_stream` and `plugin_embed`,
    /// checked against the view's own `reads` and `actions`; a view's embedded pages end when its
    /// space stops listing it.
    /// In `feed_subscribe`, `feed_unsubscribe` and `plugin_action`, `pane` may also be a plugin
    /// address ([`plugin_address`]): a pane on another server whose client reads this server's
    /// machine plugin for it, checked against that `[[pane]]` entry's `reads` and `actions`.
    /// `PROTOCOL_VERSION` 57.
    /// `PROTOCOL_VERSION` 35.
    PluginSource {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
    },
    /// Plugin pane `pane` reads feed `feed` (`<plugin>.<name>`, or `wheel.spaces`, `wheel.panes`,
    /// `wheel.agents` for wheeld's own, and `wheel.agent.transcript`, `wheel.agent.status` and
    /// `wheel.agent.requests` with `params` `{agent}`, `PROTOCOL_VERSION` 40) with `params`. The plugin is resolved in the pane's space
    /// and its backend started if it is not running. Replies `feed_update` with the feed's current
    /// `value` (null until the backend sends one), then sends a `feed_update` on this connection
    /// for each change until `feed_unsubscribe` or the connection closes. Subscribing again to the
    /// same pane, feed and params replaces the subscription. `PROTOCOL_VERSION` 36.
    FeedSubscribe {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        feed: String,
        #[serde(default)]
        params: serde_json::Value,
    },
    /// Stop sending `feed_update` for `pane`, `feed` and `params` on this connection. When no
    /// subscription to a backend feed is left, wheeld sends the backend `feed/unsubscribe`.
    /// Replies `ok`. `PROTOCOL_VERSION` 36.
    FeedUnsubscribe {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        feed: String,
        #[serde(default)]
        params: serde_json::Value,
    },
    /// Plugin pane `pane` invokes action `action` (`<plugin>.<name>`, or wheeld's own
    /// `wheel.agent.send {agent, text}` and `wheel.agent.answer {request, choice}`,
    /// `PROTOCOL_VERSION` 40) with `args`. wheeld refuses
    /// an action the pane's manifest `actions` does not list (`*` matches any run of characters)
    /// or the plugin's backend did not name in `initialize`; otherwise it starts the backend if
    /// needed, sends it `action/invoke {action: <name>, args, caller}` and replies
    /// `plugin_action` with the backend's result, or `error`. `PROTOCOL_VERSION` 37.
    PluginAction {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        action: String,
        #[serde(default)]
        args: serde_json::Value,
    },
    /// Plugin pane `pane`'s script shows artifact `artifact` inside its page (`WebView{artifact}`,
    /// ADR-0047). wheeld resolves the name in the pane's space as `wheel artifact` does (project,
    /// then machine), keeps a page for it served at `/artifacts/<id>/` as a web pane's is (watched,
    /// refreshed, `pane_reload` with `pane` the id), and replies `plugin_embed` with its id. The
    /// same pane and artifact get the same id. A plugin pane keeps its newest 16 pages, and they
    /// end with the pane. Refused for a pane that shows no plugin and for a name the space cannot
    /// resolve. `PROTOCOL_VERSION` 44.
    PluginEmbed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        artifact: String,
    },
    /// Plugin pane `pane`'s script shows video stream `stream` (`<plugin>.<name>`,
    /// `VideoStream{stream}`, ADR-0053). Refused unless the pane's `reads` match the stream and the
    /// plugin's backend named `<name>` among its `initialize` streams; starts the backend if it is
    /// not running. Replies `plugin_stream` with the unix socket the backend serves it on.
    /// `PROTOCOL_VERSION` 54.
    PluginStream {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        stream: String,
    },
    /// Restart plugin `plugin`'s backend (as resolved in `space`): wheeld stops its process (sends
    /// `shutdown`, kills its process group after 1 s), starts a new one, or starts one when none
    /// runs, and replays every feed a pane reads. Replies `ok` once the new process answered
    /// `initialize`, or `error`. `PROTOCOL_VERSION` 38.
    PluginRestart {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        plugin: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
    },
    /// The log of plugin `plugin`'s backend (as resolved in `space`), the last `tail` lines when
    /// given: its stderr (and stdout, over a unix socket) and its `log` messages. Replies
    /// `plugin_logs`. `PROTOCOL_VERSION` 36.
    PluginLogs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        plugin: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tail: Option<usize>,
    },
    /// Every artifact of every scope, each read off disk: what a pane picker offers. Replies
    /// `artifacts`.
    ArtifactLs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        /// The pane the request is about: its folder's project holds the entry, ahead of `space`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        /// A folder the list is for, ahead of `pane` and `space`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
    },
    /// Register a page that already exists, wherever it is, as an artifact: write its entry into
    /// the scope's `wheel.toml` and touch nothing in its folder. `path` is absolute and names a
    /// folder holding `index.html` or one HTML file; `name` defaults to the folder's name, or the
    /// file's name without its extension. `scope` defaults to `project`. Refused when the path holds
    /// no page, the scope already has an entry of that name, or `every` comes without `command`.
    /// Replies `artifact`.
    ArtifactAdd {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<ArtifactScope>,
        /// Whose `wheel.toml` holds a `project` entry; required.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        /// The pane the request is about: its folder's project holds the entry, ahead of `space`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// One sentence saying what the page is for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        /// The refresh command.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        /// Seconds between timed refreshes; needs `command`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        every: Option<u64>,
    },
    /// Delete one artifact's entry from its `wheel.toml`, leaving every file it names where it is:
    /// in `scope` when given, else the scope a bare name resolves to. Replies `artifact` with the
    /// entry as it was.
    ArtifactRemove {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<ArtifactScope>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        /// The pane the request is about: its folder's project holds the entry, ahead of `space`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
    },
    /// Make an ad hoc artifact permanent in scope `to`: its entry is rewritten there with no
    /// `ends_with_pane` and no `expires_at`, and a project-or-machine move
    /// deletes the entry it leaves. Its folder is not moved. The daemon first asks a person through
    /// a permission request, shown under the `from` pane's name when given; a denial changes
    /// nothing. `scope` pins which scope the artifact is in now, else the scope a bare name
    /// resolves to. Replies `artifact` with the promoted entry.
    ArtifactPromote {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        name: String,
        to: ArtifactScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<ArtifactScope>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        /// The pane the request is about: its folder's project holds the entry, ahead of `space`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        /// The pane asking, so a client shows the request on it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
    },
    /// The folder wheeld serves every page's `.wheel/` files from, and the files in it that
    /// differ from this wheeld's built-in copy. With `update`, those are written from that copy.
    /// Replies `page_files`.
    PageFiles {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(default)]
        update: bool,
    },
    /// Every built-in artifact this wheeld carries, with the version installed and the files a
    /// person edited. Replies `builtins`.
    BuiltinLs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
    },
    /// Install built-in `name` at machine scope: its files into the instance directory's
    /// `artifacts/<name>/`, its entry into the machine `wheel.toml`. Refused when that folder or a
    /// machine entry of that name is already there. Replies `builtins`.
    BuiltinInstall {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        name: String,
    },
    /// Write the version of built-in `name` this wheeld carries over the installed one. Files a
    /// person edited are handled as `on_edited` says; with `ask` and any edited, nothing changes
    /// and the reply is `builtin_edited`. Otherwise replies `builtins`.
    BuiltinUpdate {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        name: String,
        #[serde(default)]
        on_edited: OnEdited,
    },
    /// Remove installed built-in `name`: its machine entry, its folder and its record. Replies
    /// `builtins`.
    BuiltinRemove {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        name: String,
    },
    /// One artifact: in `scope` when given, else the first of `project` and `machine` whose
    /// `wheel.toml` has an entry of that name. Replies `artifact`.
    ArtifactShow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<ArtifactScope>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        /// The pane the request is about: its folder's project holds the entry, ahead of `space`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
    },
    /// Run the refresh command of the artifact web pane `pane` shows, now. Waits for the run and
    /// replies `refresh` with the runner and that run. Refused when the pane shows no
    /// artifact, or its entry declares no command.
    ArtifactRefresh {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
    },
    /// Read the values the page of web pane `pane` has written to its state store (key to JSON
    /// value): the one `key` names, or all of them. With `wait_ms`, waits up to that long for
    /// `key` to be written before replying; a key already written replies at once. Replies
    /// `page_state`. Refused when `pane` is not a web pane.
    ArtifactState {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wait_ms: Option<u64>,
    },
    /// Push one JSON value into the page of web pane `pane`, without reloading it: every open
    /// page receives it, and a page that loads later receives the latest one. Replies `ok`.
    ArtifactData {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        value: serde_json::Value,
    },
    /// Have the values pushed into web pane `pane`'s page (`artifact_data`) sent on this connection
    /// as `page_data`, the latest one first, until `page_unwatch` or the connection closes. A
    /// remote client's page reads them in place of its own `.wheel/events` stream, so it holds no
    /// connection per page. Replies `ok`.
    PageWatch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
    },
    /// Stop the `page_data` of `pane` on this connection. Replies `ok`.
    PageUnwatch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
    },
    /// Change one of an agent's config options — its model, permission mode or effort level.
    /// `config` is the option's id and `value` one of its choices' `value`s, or `true`/`false`
    /// for a boolean. The whole new list goes to every connection as a `agent_config` first,
    /// then this request's `ok` — so the setter has the new values before its own reply, and a
    /// client that redraws on either message lands on the same thing.
    AgentConfigSet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        config: String,
        value: String,
    },
    /// List the conversations the agent's program has for the directory it runs in. Replies
    /// `conversations`, newest first, with the one the agent is in flagged. The agent's store is
    /// shared with whatever else runs the same harness in that directory — Claude Code in a
    /// terminal, say — so the list holds more than this agent's own.
    AgentConversationLs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        /// At most this many conversations; absent or 0 lists them all.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// Only conversations after this one in the newest-first order: the `updated_at` of the
        /// last row of the page before. Absent starts at the newest. Needs a server at
        /// `PROTOCOL_VERSION` 31.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<String>,
        /// The `id` of that last row, which orders conversations with the same `updated_at`.
        /// Without it a conversation with the same time as `before` is not listed again.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before_id: Option<String>,
    },
    /// Put the agent in a fresh conversation. Replies `conversation` with the agent's id for it;
    /// the transcript empties and every attached client is sent the new one as a
    /// `agent_attached`. Refused while a turn is running or a message is queued.
    AgentConversationNew {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
    },
    /// Fork the agent's conversation through its first `turns` turns (a turn is one prompt and
    /// what the agent did after it) into a new agent pane split right of the agent's own, run by
    /// the agent's own harness, model and permissions. The agent's own conversation is untouched.
    /// Replies `started` with the new pane and agent once the fork's agent is ready or still
    /// starting. Refused for an agent with no
    /// conversation yet. Needs a server at `PROTOCOL_VERSION` 28.
    AgentFork {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        turns: u32,
    },
    /// Rewind the agent to the end of its first `turns` turns: the agent moves into a copy of its
    /// conversation cut there, and the conversation it leaves stays in the harness's store, so
    /// Conversations can reopen it. Replies `conversation` with the copy's id. Refused while a
    /// turn is running or a message is queued, and for an agent with no conversation yet.
    /// `PROTOCOL_VERSION` 58.
    AgentRewind {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        turns: u32,
    },
    /// Read past conversation `id` of the agent's store without loading it, to draw it above the
    /// one the agent is in. Replies `conversation_history`. Refused for an agent whose harness's
    /// store wheeld cannot read (only Claude Code's can be).
    AgentConversationHistory {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        id: String,
    },
    /// Put the agent in a past conversation, named by the `id` a `conversations` entry carries.
    /// The agent replays it and that history becomes the transcript, which every attached client
    /// is sent. A load that fails leaves the agent in the conversation it was already in.
    AgentConversationResume {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        id: String,
    },
}

/// One conversation an agent holds for a directory, as `agent/list` reports it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConversationInfo {
    /// The agent's own id for it, which `agent_conversation_resume` takes.
    pub id: String,
    /// The directory the agent had it in.
    pub cwd: String,
    /// What the agent calls it; None when it named none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// When the agent last worked in it, as an ISO 8601 timestamp; None when it gave none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    /// Whether this is the conversation the agent is in.
    pub current: bool,
    /// The last thing the agent said in it, whitespace collapsed and cut to a few hundred
    /// characters; None when the agent's store gives none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reply: Option<String>,
}

/// One control an agent offers over its own agent: which model it runs, how much it thinks,
/// whether it asks before editing. The agent names the whole set, so wheel draws whatever arrives
/// rather than knowing any option by name.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConfigOption {
    pub id: String,
    /// What to label the control.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// What the option is for: `mode`, `model`, `thought_level`, `model_config`, or anything else
    /// an agent names. None when the agent gave no category.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// The agent takes a new value only when a turn starts, so a change made while one runs would
    /// not apply to it. The daemon refuses such a change mid-turn and clients disable the control
    /// then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub next_turn: bool,
    #[serde(flatten)]
    pub kind: ConfigKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConfigKind {
    /// One value out of `choices`; `current` is one of their `value`s. An agent may group its
    /// choices under headers; wheel flattens them into one list in the order they arrived.
    Select {
        current: String,
        choices: Vec<ConfigChoice>,
    },
    Boolean {
        current: bool,
    },
    /// A kind of control this wheel cannot draw. Listed so it is visible, never set.
    Unknown,
}

/// One of wheel's own settings, as the daemon resolved it: the value in force, where that value
/// came from, and what the key is for. A reader is told the origin because a surprising value is
/// otherwise only diagnosable by opening two files and knowing which wins.
///
/// These are wheel's settings, not an agent's program options — [`ConfigOption`] above is the
/// agent's, named by the agent, and the two never mix.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SettingInfo {
    /// The key, dotted: `browser.homepage`.
    pub key: String,
    /// The value in force for whichever space this list was resolved for.
    pub value: String,
    pub origin: SettingOrigin,
    /// What the value falls back to when neither file sets it.
    pub default: String,
    /// One line a CLI or a settings window can show beside the key.
    pub help: String,
    /// What this machine's `wheel.toml` sets the key to, when it sets a value the key takes —
    /// shown even where a project's value wins over it, so a reader sees what clearing the
    /// project's would bring back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// What the `wheel.toml` of the space this list was resolved for sets the key to, likewise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The key belongs to this machine alone: a project's `wheel.toml` cannot set it, and the
    /// daemon refuses a write that does not say `machine`. A client leaves it out of a project's
    /// page rather than drawing a field the daemon would refuse.
    #[serde(default)]
    pub machine_only: bool,
    /// What is wrong with a layer this key could have come from: a file that cannot be read or
    /// parsed, or a value in one that the key does not take and which was therefore ignored. The
    /// value in force is the layer below it, and this is how a reader is told why — otherwise a
    /// setting a person wrote and wheel refused would be invisible outside the daemon's log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// What the key takes, so a client draws the right control without knowing the key.
    #[serde(default)]
    pub kind: SettingKind,
    /// The words a `choice` key takes, in the order to list them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    /// What to call each of `choices`, where the value is not what a person reads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choice_names: Vec<String>,
    /// The bounds of an `int` or `float` key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// The step of a numeric key a client draws as a slider between `min` and `max`; None for a
    /// key typed or stepped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    /// What a slider's number counts, such as `MB`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// The absolute path of this machine's `wheel.toml`, whether or not it exists yet.
    #[serde(default)]
    pub machine_file: String,
    /// The absolute path of the `wheel.toml` of the space this list was resolved for; none when
    /// there was no space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_file: Option<String>,
}

/// What a setting's value is: free text, one of a set of words, a number, a switch, or some of a
/// set of words in the order the person wants them.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SettingKind {
    #[default]
    Text,
    Choice,
    Int,
    Float,
    Bool,
    /// A comma-separated list of the words in `choices`, each at most once; its order is the
    /// setting.
    Ordered,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PresetAction {
    Ls,
    Save,
    Use,
    Rm,
}

/// Which settings a preset holds: the terminal's look, the chat's, or the rest of the app's.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PresetArea {
    Terminal,
    Chat,
    Interface,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PresetInfo {
    pub area: PresetArea,
    pub name: String,
    /// The values in force on this machine are the preset's.
    pub current: bool,
}

/// Which of the three layers a setting's value came from. A project's `wheel.toml` wins over the
/// machine-wide one, key by key, and the built-in default is what neither file setting means.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SettingOrigin {
    #[default]
    Default,
    /// This machine's `wheel.toml`, `~/.wheel/wheel.toml`.
    Machine,
    /// The `wheel.toml` at the root of the space this list was resolved for.
    Project,
}

/// One value a `select` option can take.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConfigChoice {
    pub value: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The choice the agent's own configuration gives a new agent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "ev", rename_all = "snake_case")]
pub enum ServerMsg {
    /// The reply to `hello`: what the daemon offers, the same fields `status` carries.
    Hello {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        protocol: u32,
        compat: u32,
        ops: Vec<String>,
    },
    Status {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        version: String,
        #[serde(default)]
        tailnet: TailnetInfo,
        /// The protocol the server speaks (`PROTOCOL_VERSION`); 1 from a server that predates it.
        #[serde(default = "first_protocol")]
        protocol: u32,
        /// The server's compatibility level (`COMPAT`); 0 from a server that predates it. A
        /// client connects only at its own level (ADR-0050).
        #[serde(default)]
        compat: u32,
        /// The op of every `ClientMsg` the server handles (`ops()`); a client sends no other.
        #[serde(default)]
        ops: Vec<String>,
        /// The ops a client logs only when one fails ([`QUIET_OPS`]).
        #[serde(default)]
        quiet_ops: Vec<String>,
        /// Each held lease (`lease_claim`) and its holder's connection id, so a client that missed a
        /// `lease` event, or connected after it, reads who holds what.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        leases: std::collections::BTreeMap<String, String>,
        /// The agent the latest voice call talks to (`agent_voice`), whose turns carry the voice line.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voice: Option<String>,
        /// The voice agent speaking for `voice` while it runs (ADR-0059).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voice_agent: Option<VoiceAgentInfo>,
        uptime_secs: u64,
        log_path: String,
        terms: Vec<TermInfo>,
        perms: Vec<PermInfo>,
        spaces: Vec<SpaceInfo>,
        /// The sessions, in order, each naming its spaces' ids in order (ADR-0021).
        #[serde(default)]
        sessions: Vec<SessionInfo>,
        /// How many times this daemon has written the layout to its state file. A browser pane's
        /// page is saved a moment after it changes and coalesced with whatever else asks in that
        /// moment, so this is how a reader tells one write per burst of navigation from one write
        /// each — there is nothing else a program could compare.
        #[serde(default)]
        layout_saves: u64,
        /// The number of the layout in `spaces` and `sessions`, as in `spaces`'s `rev`.
        #[serde(default)]
        layout_rev: u64,
        /// How many client messages this daemon has handled since it started, keyed
        /// `<client> <op>`: client `mac` (the Mac app), `local` (the CLI and other local
        /// connections) or `device` (a paired device: a phone, or a Mac attached remotely). A
        /// rate is two readings apart; it is how a check tells a client that asks once from one
        /// that asks on every redraw.
        #[serde(default)]
        requests: std::collections::BTreeMap<String, u64>,
        /// One per web pane whose folder is watched, sorted by pane.
        #[serde(default)]
        watches: Vec<WatchInfo>,
        /// The mark of each page's last `pane_reload`, by pane or page id; a page never told to
        /// reload is absent. A client keeps the mark each page it holds was loaded at, and loads
        /// again one whose mark here differs: that reload was sent while the client could not act
        /// on it. `PROTOCOL_VERSION` 60.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        reloads: std::collections::BTreeMap<String, u64>,
        /// One per web pane whose artifact declares a refresh command, sorted by pane.
        #[serde(default)]
        refreshes: Vec<RefreshInfo>,
        /// Every coding agent's usage as the strip and the Usage window show it.
        #[serde(default)]
        usage_board: Box<UsageBoard>,
        /// Each space's title-row buttons by space id, as `title_buttons` lists them, so a client
        /// draws a space's row whole from its first frame.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        title_buttons: std::collections::BTreeMap<String, Vec<TitleButtonInfo>>,
        /// Each space's plugin views (`[[view]]`, ADR-0064) by space id, as `views_changed` sends
        /// them.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        views: std::collections::BTreeMap<String, Vec<ViewInfo>>,
        /// Every agent the daemon knows, with whether its program was found, sorted by name.
        #[serde(default)]
        agents: Vec<AgentInfo>,
        /// Why the shell integration (the zsh and bash startup files, the `claude` and `codex`
        /// wrappers, the `wheel` link beside them) is not fully in place; None when it is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shell_integration: Option<String>,
        /// The PATH wheeld runs with, which agent lookups, terminals and agents use, and where it
        /// came from.
        #[serde(default)]
        login_path: LoginPath,
        /// Whether the daemon's logs, its usage journal and the apps' lines are reaching the log
        /// store `logs.push_url` names.
        #[serde(default)]
        logs: Box<LogShipping>,
        /// Which program this daemon runs from, and whether it can open the folders macOS
        /// guards.
        #[serde(default)]
        host: Box<HostAccess>,
        /// Every stream group started since this daemon began, running or stopped, by space then
        /// group.
        #[serde(default)]
        streams: Vec<StreamStatus>,
        /// What each space's `[strip] command` last printed, by space id; a space
        /// with no command is not listed and its row draws the built-in strip.
        #[serde(default)]
        strips: Vec<StripText>,
    },
    TermOpened {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        id: String,
        pid: Option<u32>,
    },
    /// Every coding agent's usage as the strip and the Usage window show it, in reply to `usage`.
    Usage {
        req: u64,
        board: UsageBoard,
    },
    /// A background task's output, in reply to `task_output`: its last 256 KB as text, and
    /// whether earlier output was left out.
    TaskOutput {
        req: u64,
        text: String,
        truncated: bool,
    },
    /// How remote clients reach this daemon, in reply to `remote_info`. `listen` is the
    /// `remote.listen` setting the daemon started with, None when remote access is off (the other
    /// fields are then empty, and so are they when `problem` says the listener did not start). `addresses` are the machine's interface addresses and hostname, any
    /// of which a client may dial on `port`; `fingerprint` is the SHA-256 of the daemon's
    /// certificate in DER, lowercase hex, which a client pins instead of trusting an authority.
    Remote {
        req: u64,
        listen: Option<String>,
        addresses: Vec<String>,
        port: u16,
        fingerprint: String,
        /// Why the listener is not running although `listen` is set.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        problem: Option<String>,
        /// This wheeld's id (`status.host.id`), which a client pairing with it records.
        #[serde(default)]
        server: String,
        #[serde(default)]
        tailnet: TailnetInfo,
    },
    /// A pairing token, in reply to `pairing_issue`. It works once and stops working at
    /// `expires_ms` (unix ms).
    Pairing {
        req: u64,
        token: String,
        expires_ms: u64,
    },
    /// The paired devices, in reply to `device_list`.
    Devices {
        req: u64,
        devices: Vec<DeviceInfo>,
    },
    /// The tailnet node moved. Sent to local clients only: it carries the login link.
    TailnetChanged {
        tailnet: TailnetInfo,
    },
    /// The paired devices changed: one paired, connected, disconnected or was revoked. Sent to
    /// every connection.
    DevicesChanged {
        devices: Vec<DeviceInfo>,
    },
    /// The first frame of a connection that paired: the credential this device presents from now
    /// on. Sent to that connection alone.
    Paired {
        device: String,
        credential: String,
        /// This wheeld's id (`status.host.id`), which the device records beside its credential.
        #[serde(default)]
        server: String,
    },
    /// A remote client connected, whether it paired just now or presented its credential. Sent
    /// to every connection.
    DeviceConnected {
        device: String,
        name: String,
        address: String,
        paired: bool,
    },
    /// The usage board changed: a reading was taken, or the agents, meters or labels settings were written.
    /// Sent to every connection.
    UsageChanged {
        board: UsageBoard,
    },
    /// The answer to `agent_steps`: the agent's steps, in order; none when it lists none.
    AgentSteps {
        req: u64,
        agent: String,
        entries: Vec<PlanItem>,
    },
    /// The message is queued as `turn`; its `user`, `turn_start`, `turn_end` and `error` events
    /// carry this id.
    AgentQueued {
        req: u64,
        agent: String,
        turn: u64,
    },
    /// The answer to `agent_attach` when the target is a terminal pane with a coding agent's TUI
    /// in its foreground: the daemon sees no events of it, only which agent it is (`claude`,
    /// `codex` or `pi`), what its hooks last reported and the context its sampler read.
    AgentInTerminal {
        req: u64,
        pane: String,
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<ReportedStatus>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<ContextUse>,
    },
    /// The answer to `agent_send` and `agent_send_held` to a terminal pane's agent: the message was pasted into its
    /// composer and submitted. `queued` is true when the agent's hooks said it was mid-turn, so
    /// the message waits behind that turn.
    AgentTyped {
        req: u64,
        pane: String,
        agent: String,
        queued: bool,
    },
    /// The answer to `agent_wait`: the agent and its pane, its state, and
    /// whether it was ready.
    AgentWaited {
        req: u64,
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        state: AgentState,
        ready: bool,
    },
    /// One agent event of an `agent_events_follow` stream: `event` is the JSON a `[[hook]]`
    /// reads on stdin (`event`, `agent`, `pane`, `space`, `text`, `at_ms`, `perm`, `request`).
    AgentEventsLine {
        req: u64,
        event: serde_json::Value,
    },
    /// An `agent_events_follow` stream fell behind and `missed` events were dropped.
    AgentEventsMissed {
        req: u64,
        missed: u64,
    },
    /// Replace the whole conversation view of `agent` with `events`. Sent on attach, and again
    /// when this connection fell behind and missed events.
    AgentAttached {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        agent: String,
        state: AgentState,
        events: Vec<StampedEvent>,
        /// The controls the agent offers over this agent, empty while it is still starting and
        /// for an agent that offers none.
        #[serde(default)]
        config: Vec<ConfigOption>,
        /// How full the conversation's context window is, as the agent last reported it; unset
        /// while the agent has reported none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<ContextUse>,
        /// The daemon's clock when it sent this, in milliseconds since the Unix epoch. Event
        /// stamps are on that clock; a client compares it with its own to time a running line.
        now: u64,
    },
    /// The conversations an agent's program holds for its directory, newest first.
    Conversations {
        req: u64,
        agent: String,
        conversations: Vec<ConversationInfo>,
        /// Whether older conversations remain after this page.
        #[serde(default)]
        more: bool,
    },
    /// Past conversation `id` of an agent, for `agent_conversation_history`: its events as the
    /// transcript would hold them, turns numbered from 1, none stamped. `found` is false, with no
    /// events, when the agent's store does not hold it.
    ConversationHistory {
        req: u64,
        agent: String,
        id: String,
        found: bool,
        #[serde(default)]
        events: Vec<StampedEvent>,
    },
    /// The conversation an agent is in now, after a `agent_conversation_new` or
    /// `agent_conversation_resume`: the agent's own id for it.
    Conversation {
        req: u64,
        agent: String,
        id: String,
    },
    /// The reply to `store_get`: the entry, or none when no value is saved under the key.
    StoreValue {
        req: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entry: Option<StoreEntry>,
    },
    /// The reply to `store_list`: one page of entries, newest first, and the cursor for the next
    /// page, none on the last.
    StoreValues {
        req: u64,
        entries: Vec<StoreEntry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
    },
    /// The reply to `store_delete`: whether a value was there to delete.
    StoreDeleted { req: u64, deleted: bool },
    /// The reply to `store_usage`: one row per plugin, scope and scope id holding any value.
    StoreUsage { req: u64, rows: Vec<StoreUsageRow> },
    /// The reply to `lease_claim`: the id of this connection, as `lease` names the holder.
    LeaseClaimed {
        req: u64,
        key: String,
        owner: String,
    },
    /// Sent to every connection when the lease `key` changes hands: the holder's connection id, or none once
    /// it is released or its connection closed. A client that held it and reads another owner has lost it.
    Lease {
        key: String,
        owner: Option<String>,
    },
    /// What the voice agent says for the voiced agent `agent` (ADR-0059), sent as it streams to the
    /// connection that named the agent: `text` is a chunk to append, spoken for the voiced
    /// agent's turn `turn`, and `ms` the milliseconds since the person's message of that turn was
    /// sent. `done` (with no text) ends what it says for one feed: a message, a step of the turn or its reply;
    /// a feed it says nothing about sends no event at all. `reply`: the
    /// feed is the voiced agent's finished reply, not the acknowledgement of the person's message. Never part of the
    /// voiced agent's transcript.
    VoiceSaid {
        agent: String,
        turn: u64,
        #[serde(default)]
        text: String,
        ms: u64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        done: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reply: bool,
    },
    /// The voice agent speaking for `agent` ended on its own, sent to the connection that holds
    /// the `voice` lease: nothing more of it is coming.
    VoiceGone {
        agent: String,
    },
    /// One step of an agent's conversation. `text` events are chunks: append each to the last.
    /// An agent that ends sends an `error` with no `turn`, then nothing more.
    Agent {
        agent: String,
        event: StampedEvent,
    },
    /// Sent to every connection whenever an agent's state changes. An unsolicited `status` (no
    /// `req`) means this connection missed daemon-wide events: replace the permission list and the
    /// layout with the ones it carries.
    AgentStateChanged {
        agent: String,
        state: AgentState,
    },
    /// A pane's status, or its space's, changed; sent once per change and never for a recompute
    /// that gives the same value. `pane` is none when only the space's status changed (a pane
    /// closed). A client applies it to what it holds, and reads the truth in the next `status`.
    StatusChanged {
        space: String,
        pane: Option<String>,
        status: Option<PaneStatus>,
        space_status: Option<PaneStatus>,
    },
    /// Sent to every connection whenever an agent's config options change: when the agent takes a
    /// `agent_config_set`, when it changes one itself, and once when a new agent process names
    /// them. Replaces the whole list for that agent.
    AgentConfig {
        agent: String,
        options: Vec<ConfigOption>,
    },
    /// Sent to every connection whenever an agent's context use changes: after a turn, after a
    /// compaction, and unset when the agent moves to another conversation. A connection that
    /// attaches is told the current figure in `agent_attached`.
    AgentContext {
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<ContextUse>,
    },
    /// Sent to every connection when an agent's program lists the slash commands it accepts, and to a
    /// connection right after it attaches once the agent has. Replaces the whole list; a composer
    /// offers only the commands in it.
    AgentCommands {
        agent: String,
        commands: Vec<String>,
    },
    /// Sent to every connection whenever what the status line under an agent's composer shows
    /// besides its context and controls changes: the directory it works in, that directory's git
    /// branch and changes, and the background tasks it has running. A connection that attaches is
    /// told the current value right after `agent_attached`.
    AgentFooter {
        agent: String,
        footer: AgentFooter,
    },
    /// Sent to every connection when a client sent `notify`. Not repeated to a later connection. The Mac app shows it; the iOS app does not.
    Toast {
        id: String,
        level: NoticeLevel,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        buttons: Vec<ToastButton>,
    },
    /// Sent to every connection when a client sent `notify_clear`.
    ToastClear { id: String },
    /// Sent to every connection when wheeld receives SIGTERM or SIGINT, before it exits: the
    /// connection is about to close because wheeld is stopping, not because it crashed. Whoever
    /// stopped it (a restart, a stop, a logout) is not said; a client that expects a restart
    /// waits for the socket to come back.
    Stopping,
    /// Sent to every connection when an agent's notice goes up (`notice` set) or comes down
    /// (unset), and to a connection right after it attaches while one is up. A notice is a
    /// status for the person — a conversation that would not reopen — held in the daemon's
    /// memory only: never part of the transcript, never saved, gone after a daemon restart, a
    /// conversation change or `agent_notice_dismiss`.
    AgentNotice {
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notice: Option<String>,
    },
    /// Sent to every connection when an agent's title is set or cleared, and to a connection
    /// right after it attaches while one is set. The title is the conversation's first message
    /// cut to one line; the daemon holds it, so every client shows the same.
    AgentTitle {
        agent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    /// Sent to every connection: an agent is waiting for a person to allow or deny something.
    PermRequested {
        perm: PermInfo,
    },
    /// Sent to every connection once a request is answered, so the others drop it.
    PermResolved {
        id: String,
        choice: String,
    },
    /// Sent to every connection after any change to spaces or panes: replace the whole layout
    /// with this one. An unsolicited `status` carries the same fields.
    Spaces {
        spaces: Vec<SpaceInfo>,
        #[serde(default)]
        sessions: Vec<SessionInfo>,
        /// The layout's number: wheeld raises it on every change, so of two layouts the higher is
        /// the newer. 0 from a wheeld that does not number them.
        #[serde(default)]
        rev: u64,
    },
    /// Sent to every connection after a request to show a space or a pane in it (`wheel space
    /// focus`, `wheel pane focus`, or `focus` on an op that makes one). It is a request, not a
    /// view: the daemon never sends one client's view to another.
    SpaceFocused {
        space: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
    },
    /// The answer to `client_ls`: every attached client that has reported a view.
    Clients {
        req: u64,
        clients: Vec<ClientInfo>,
    },
    /// Sent to every connection: a client showing `pane` reloads it. A web pane's page opens again,
    /// sent when a file under its folder changes (changes within 200ms of each other send one) and
    /// on `pane_reload`; a browser pane reloads the page each browser is on, and a plugin pane runs
    /// its script again from the top with no state kept, both only on `pane_reload`.
    PaneReload {
        pane: String,
        /// The page's mark from now on, as `status` lists it in `reloads`; 0 from a wheeld that
        /// keeps none.
        #[serde(default)]
        mark: u64,
    },
    /// Sent to every connection when an artifact's entry is deleted (`artifact_remove`, or the
    /// sweep of an artifact whose lifetime is over). `cwd` is the directory of the space whose
    /// `wheel.toml` held a `project` entry, and absent for a `machine` one: with `scope` and
    /// `name` it is everything a client needs to name the browser storage the artifact's page kept.
    ArtifactGone {
        scope: ArtifactScope,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    /// One artifact, in reply to `artifact_new`, `artifact_add`, `artifact_remove` or `artifact_show`.
    Artifact {
        req: u64,
        artifact: ArtifactInfo,
    },
    /// In reply to `page_files`: the folder pages get their `.wheel/` files from.
    PageFiles {
        req: u64,
        files: PageFiles,
    },
    /// Every built-in artifact as it is now, in reply to `builtin_ls`, `builtin_install`,
    /// `builtin_update` and `builtin_remove`.
    Builtins {
        req: u64,
        builtins: Vec<BuiltinInfo>,
    },
    /// In reply to `builtin_update` with `on_edited: ask`: the installed files a person edited,
    /// each with what the update would do to it. Nothing was changed.
    BuiltinEdited {
        req: u64,
        name: String,
        edited: Vec<EditedFile>,
    },
    /// A web pane's page state, in reply to `artifact_state`: `values` holds the requested key, or
    /// every key; `timed_out` is true when `wait_ms` ran out before the key was written.
    PageState {
        req: u64,
        values: std::collections::BTreeMap<String, serde_json::Value>,
        timed_out: bool,
    },
    /// Every plugin package, in reply to `plugin_ls`, ordered project, machine, built-in: the
    /// order an id resolves in, so the first record carrying an id is the one a pane runs.
    Plugins { req: u64, plugins: Vec<PluginInfo> },
    /// One plugin's panes and agent actions with their text, in reply to `plugin_help`.
    PluginHelp { req: u64, help: PluginHelp },
    /// The reply to `link_preview`.
    LinkPreview {
        req: u64,
        address: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card: Option<LinkCard>,
    },
    /// A plugin pane's script: the reply to `plugin_source` (with its `req`), and sent unasked to
    /// every connection whenever the script file of a plugin pane some space shows changes on
    /// disk (`req` absent), a view's script whenever it changes too (with `pane` its address and
    /// `plugin_pane` the view's id). `chunk` names the script for error messages (`<plugin>/<script>`).
    /// `modules` holds every other `.luau` file of the package, keyed by its path in the package
    /// (`lib/ui.luau`), for the script's `require`; a change to one is sent like a change to the
    /// script. `PROTOCOL_VERSION` 39.
    PluginSource {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        plugin: String,
        plugin_pane: String,
        chunk: String,
        source: String,
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        modules: std::collections::BTreeMap<String, String>,
    },
    /// A change to a feed a pane reads (`feed_subscribe`): the whole new `value`, or `patch`, an
    /// RFC 6902 JSON Patch to apply to the value the pane holds. The reply to `feed_subscribe`
    /// (with its `req`) always carries `value`: the feed's value, so for a backend feed nobody
    /// read yet it comes when the backend sends its first `feed/update`, or at once, stale, while
    /// the backend is down. `stale: true` (with `value`, the last one the
    /// backend sent) says the backend that publishes the feed is down; a `feed_update` without
    /// `stale` is fresh. `PROTOCOL_VERSION` 36; `stale` 38.
    FeedUpdate {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        pane: String,
        feed: String,
        #[serde(default)]
        params: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        patch: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        stale: bool,
    },
    /// The backend's answer to `plugin_action`: `result` is what its `action/invoke` returned.
    PluginAction {
        req: u64,
        pane: String,
        action: String,
        #[serde(default)]
        result: serde_json::Value,
    },
    /// The page a plugin pane embeds, in reply to `plugin_embed`: `id` is the page id to load at
    /// `/artifacts/<id>/`, `scope` where the name resolved.
    PluginEmbed {
        req: u64,
        pane: String,
        artifact: String,
        scope: ArtifactScope,
        id: String,
    },
    /// Where a plugin pane's video stream is served, in reply to `plugin_stream`: `socket` is the
    /// unix socket path the client connects to.
    PluginStream {
        req: u64,
        pane: String,
        stream: String,
        socket: String,
    },
    /// A plugin backend's log, in reply to `plugin_logs`: `path` is the file, `text` its last lines.
    PluginLogs {
        req: u64,
        plugin: String,
        path: String,
        text: String,
    },
    /// Every artifact, in reply to `artifact_ls`, ordered project, machine — the order a bare
    /// name resolves in, so the first record carrying a name is the one that name means.
    /// `resolves` says that outright: the scope a bare name lands in, per name.
    Artifacts {
        req: u64,
        artifacts: Vec<ArtifactInfo>,
        resolves: std::collections::BTreeMap<String, ArtifactScope>,
    },
    /// Wheel's settings as the daemon resolved them, in reply to `settings_ls`, `setting_set` or
    /// `setting_unset`, and sent to every connection after a write or a removal.
    ///
    /// `space` is the space the list was resolved for — the one asked about, or the space being
    /// shown when the asker named none — and `None` only when it was resolved against no space at
    /// all, which is the machine-wide view. A client that holds another space's view asks again
    /// for that space rather than taking this list for it.
    Settings {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
        settings: Vec<SettingInfo>,
    },
    /// Every saved preset, in reply to `preset`.
    Presets {
        req: u64,
        presets: Vec<PresetInfo>,
    },
    /// One pane's refresh runner, in reply to `artifact_refresh`: `last` is the run it just made.
    Refresh {
        req: u64,
        refresh: RefreshInfo,
    },
    /// The directories spaces were made for, newest first, in reply to `dir_recent`.
    DirRecent {
        req: u64,
        dirs: Vec<RecentDir>,
    },
    /// The subfolders of `path` (expanded and absolute), in reply to `dir_list`. `error` is set,
    /// and `dirs` empty, when the folder is missing or cannot be read.
    DirList {
        req: u64,
        path: String,
        dirs: Vec<DirEntry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The entries of a Files pane's folder, in reply to `fs_list`. `path` is the request's,
    /// relative to the pane's folder.
    FsList {
        req: u64,
        pane: String,
        path: String,
        entries: Vec<FsEntry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Something under Files pane `pane`'s folder changed, sent to a connection that asked
    /// `fs_watch`. `paths` are the changed paths relative to the pane's folder, `""` for the
    /// folder itself.
    FsChanged {
        pane: String,
        paths: Vec<String>,
    },
    /// A file watched with `file_watch` changed. `path` and `cwd` are the request's own; `resolved`
    /// and `found` are what a `file_peek` would answer now.
    FileChanged {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        resolved: String,
        found: bool,
    },
    /// A file's lines, in reply to `file_peek`. `path` is the absolute path the request named
    /// (symlinks resolved) when the file exists, else the request's path with `~` expanded. `start` is the
    /// number of the first of `lines`. `error` says why a file that exists gave no lines.
    FilePeek {
        req: u64,
        path: String,
        found: bool,
        start: u32,
        lines: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// In reply to `file_watch`: wheeld watches this file and sends `file_changed` when it
        /// moves. Unset, the client asks again when it needs a newer answer.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        watched: bool,
    },
    /// A picture with its natural size in points, in reply to `diagram` or `svg_image`: `path` is
    /// the PNG on wheeld's machine, read with `GET /file`; `error` (and no `path`) when the source
    /// did not lay out or draw.
    Diagram {
        req: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default)]
        width: f32,
        #[serde(default)]
        height: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The homes found for an agent and, when `agent_homes` named a path, that path's own
    /// reading, in reply to `agent_homes`. `error` says why the agent is not one wheel knows.
    AgentHomes {
        req: u64,
        homes: Vec<AgentHome>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checked: Option<AgentHome>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The browsing roots as absolute paths, in reply to `dir_roots`.
    DirRoots {
        req: u64,
        roots: Vec<String>,
    },
    /// The reply to `pane_exit`.
    PaneExit {
        req: u64,
        pane: String,
        #[serde(flatten)]
        exit: PaneExit,
    },
    /// A request that made something (a space, a pane) succeeded; `id` names it.
    Created {
        req: u64,
        id: String,
        /// The `panes.placement` strategy that chose the side of a `pane_split` with no side.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placed_by: Option<String>,
        /// The file a `pane_open` with `reuse` put in the pane, as wheeld resolved it; a client
        /// matches it against the pane's open file to go to a line.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
    /// `pane_start` put something in `pane`. For an agent, `agent` names its agent and
    /// `state` is where it stood when the wait ended: `ready` or `busy`, or `starting` or
    /// `failed` when the wait ran out first.
    Started {
        req: u64,
        pane: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<AgentState>,
    },
    /// The fixed brief and the guidance files `GuidanceLs` asked for: the file for every agent
    /// first, then one per agent in key order.
    Guidance {
        req: u64,
        brief: String,
        /// The brief and then the guidance for the agent asked about (every agent's alone when
        /// none was). An agent's own brief has its pane's artifacts and seat line between the two;
        /// they differ per pane and are left out here.
        given: String,
        files: Vec<GuidanceFile>,
        /// What each turn of a Claude or Codex agent carries, hidden, while voice mode talks to it (ADR-0055).
        #[serde(default)]
        voice_line: String,
        /// The brief of the voice agent that speaks for it then (ADR-0059).
        #[serde(default)]
        voice_brief: String,
    },
    /// The path `GuidancePath` made.
    GuidancePath {
        req: u64,
        path: String,
    },
    /// The bookmarks `BookmarkLs` asked for.
    Bookmarks {
        req: u64,
        bookmarks: Vec<BookmarkInfo>,
    },
    /// The title-row buttons `TitleButtonLs` asked for.
    TitleButtons {
        req: u64,
        space: String,
        buttons: Vec<TitleButtonInfo>,
    },
    /// A space's title-row buttons changed: the files changed or a `state` command printed
    /// something new. Sent to every client, and for a space `space_create` makes before the `spaces` broadcast
    /// that first lists it.
    TitleButtonsChanged {
        space: String,
        buttons: Vec<TitleButtonInfo>,
    },
    /// A space's `[strip] command` printed a new line, failed, or was set or removed; `strip`
    /// none means the space's row draws the built-in strip again. Sent to every client.
    StripChanged {
        space: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        strip: Option<StripText>,
    },
    /// The plugin views a space offers changed: a package with a `[[view]]` was added, removed or
    /// its manifest edited. Sent to every client, and once per space when wheeld first lists it.
    ViewsChanged {
        space: String,
        views: Vec<ViewInfo>,
    },
    /// The groups `StreamLs` asked for, in group name order.
    Streams {
        req: u64,
        groups: Vec<StreamGroupInfo>,
    },
    /// The group `StreamStart` started or found running.
    StreamStarted {
        req: u64,
        stream: StreamStatus,
    },
    /// Merged lines of a group: the answer to `StreamTail` and, under a following tail's `req`,
    /// each batch after it. `ended` is set on the last, when the group stopped.
    StreamLines {
        req: u64,
        lines: Vec<StreamLine>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        ended: bool,
    },
    /// The processes `space_procs` found, in pane order, each pane's processes in pid order.
    Procs {
        req: u64,
        space: String,
        procs: Vec<ProcInfo>,
    },
    /// The processes of the space this connection watches (`procs_watch`), sent unasked each time
    /// the daemon samples them.
    ProcsSample {
        space: String,
        procs: Vec<ProcInfo>,
    },
    /// A value pushed into web pane `pane`'s page, sent unasked to a connection that watches it
    /// (`page_watch`). `data` is the value as JSON text, what the page's `.wheel/events` stream
    /// carries in its `data:` line.
    PageData {
        pane: String,
        data: String,
    },
    /// What `pane_info` found: the pane's id, its kind (`agent`, `terminal`, `web`, `browser`
    /// or `empty`) and its fields in the order a client lists them.
    PaneInfo {
        req: u64,
        pane: String,
        kind: String,
        fields: Vec<InfoField>,
        /// The login folder an agent pane runs under and the usage account read from it; unset
        /// for any other pane.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        login: Option<PaneLogin>,
        /// The block another agent reads to reach this pane ([`pane_ref::PaneRef::block`]).
        #[serde(default)]
        reference: String,
    },
    /// The panes of a `pane_running` that hold a running process; empty when closing them all
    /// stops nothing.
    PanesRunning {
        req: u64,
        running: Vec<RunningPane>,
    },
    /// What `pane_view` left `pane` showing: `view` is `agent` or `terminal` (none for any other
    /// kind), and `conversation` the Claude Code agent id it shows, when it shows one.
    PaneView {
        req: u64,
        pane: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        view: Option<PaneView>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<String>,
        /// How long the switch took, in milliseconds. Unset when `to` was not given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        switch_ms: Option<u64>,
    },
    /// The console messages `pane_console_read` asked for, oldest first.
    Console {
        req: u64,
        pane: String,
        entries: Vec<ConsoleEntry>,
    },
    /// Sent to every connection when a browser pane's page writes to its console: the new
    /// entries only, and whose copy of the page wrote them (`mac` or `phone`). A client
    /// following a pane's console prints those of the copy it follows.
    PaneConsoleAppended {
        pane: String,
        on: String,
        entries: Vec<ConsoleEntry>,
    },
    /// `pane_browser_open` read its text as `url`: the client that asked goes there itself, or,
    /// with `on`, the browser it named went there.
    Opened {
        req: u64,
        pane: String,
        url: String,
    },
    /// `pane_home` read or set the home of browser pane `pane`: `url` is the home it holds now.
    PaneHome {
        req: u64,
        pane: String,
        url: String,
    },
    /// `pane_shot` wrote `bytes` bytes of PNG to `path`, which is complete.
    PaneShot {
        req: u64,
        pane: String,
        path: String,
        bytes: u64,
    },
    /// `pane_render` drew `pane` as the PNG at `path` on wheeld's machine (`GET /file` reads it):
    /// `bytes` long, `width` × `height` device pixels, by `renderer` (the adapter, as in
    /// `llvmpipe (LLVM 21.1.0, 256 bits) Vulkan Cpu`) in `ms` milliseconds. `notes` says what a
    /// reader of a web page's picture should know: the page's errors, and whether it was still
    /// changing.
    PaneRendered {
        req: u64,
        pane: String,
        path: String,
        bytes: u64,
        width: u32,
        height: u32,
        profile: String,
        renderer: String,
        ms: u64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        notes: Vec<String>,
    },
    /// What `pane_data` read.
    PaneData {
        req: u64,
        #[serde(flatten)]
        data: PaneData,
    },
    /// Sent to one connection that sent `render_offer`: draw `pane` as a PNG and answer with its
    /// bytes in `PUT /render/<id>` ([`render_target`]) or with `render_refused`, naming this `id`.
    RenderPane {
        id: u64,
        pane: String,
        /// Draw the pane's whole scrollable content as one tall image.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        full: bool,
    },
    /// `pane_inspect` `record` wrote `bytes` bytes of movie to `path`: `frames` frames over
    /// `millis` milliseconds.
    PaneRecorded {
        req: u64,
        pane: String,
        path: String,
        bytes: u64,
        frames: u64,
        millis: u64,
    },
    /// Sent to one connection that sent `render_offer`: run `action` (`eval`, `dom`, `shot`, `record` or `open`, see
    /// `pane_inspect`) on browser pane `pane` with `arg`, and answer with `inspected` (`eval`,
    /// `dom`), the PNG (`shot`) or movie (`record`) in `PUT /render/<id>` ([`render_target`]), or
    /// `render_refused`, naming this `id`.
    InspectPane {
        id: u64,
        pane: String,
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        arg: Option<String>,
    },
    /// Sent to one connection that sent `feed_offer`: someone is watching `pane`. Send its
    /// pictures as `PUT /feed-picture/<id>` until `feed_stop`, or answer `feed_ended`.
    FeedStart { id: u64, pane: String },
    /// Nobody watches feed `id` any more: stop sending it.
    FeedStop { id: u64 },
    /// Apply `events` to the pane of feed `id`, in order, and answer `feed_input_done`.
    FeedInput {
        id: u64,
        input: u64,
        events: Vec<FeedEvent>,
    },
    /// `pane_inspect` `eval` or `dom` finished: `text` is the result.
    Inspected {
        req: u64,
        pane: String,
        text: String,
    },
    /// Sent to the connection that sent `window_offer`: run `command` and answer with
    /// `window_answer`, naming this `id`.
    WindowRequest {
        id: u64,
        #[serde(flatten)]
        command: WindowCommand,
    },
    /// The Mac app's answer to a `window` command.
    WindowReply {
        req: u64,
        data: serde_json::Value,
    },
    /// A request that has no other reply succeeded.
    Ok {
        req: u64,
    },
    /// A request failed. `term` names the terminal when the request was a terminal op
    /// (`term_resize`, `term_close`), so a failure with no `req`
    /// still ties to its terminal.
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        req: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        term: Option<String>,
        message: String,
    },
}

impl ServerMsg {
    /// What a `status` says its server offers; None for any other message.
    pub fn offer(&self) -> Option<Offer> {
        match self {
            ServerMsg::Status {
                compat,
                protocol,
                ops,
                quiet_ops,
                ..
            } => Some(Offer {
                compat: *compat,
                protocol: *protocol,
                ops: ops.iter().cloned().collect(),
                quiet_ops: quiet_ops.iter().cloned().collect(),
            }),
            _ => None,
        }
    }

    /// The `req` of the request this message answers; None for a message the daemon sends
    /// unprompted, and for a reply to a request sent without one. The match names every variant,
    /// so a new one cannot be left out.
    pub fn req(&self) -> Option<u64> {
        match self {
            ServerMsg::Hello { req, .. }
            | ServerMsg::Status { req, .. }
            | ServerMsg::TermOpened { req, .. }
            | ServerMsg::AgentAttached { req, .. }
            | ServerMsg::Settings { req, .. }
            | ServerMsg::PluginSource { req, .. }
            | ServerMsg::FeedUpdate { req, .. }
            | ServerMsg::Error { req, .. } => *req,
            ServerMsg::Presets { req, .. } => Some(*req),
            ServerMsg::Streams { req, .. }
            | ServerMsg::StreamStarted { req, .. }
            | ServerMsg::StreamLines { req, .. }
            | ServerMsg::Usage { req, .. }
            | ServerMsg::TaskOutput { req, .. }
            | ServerMsg::Remote { req, .. }
            | ServerMsg::Pairing { req, .. }
            | ServerMsg::WindowReply { req, .. }
            | ServerMsg::Devices { req, .. }
            | ServerMsg::AgentSteps { req, .. }
            | ServerMsg::AgentQueued { req, .. }
            | ServerMsg::AgentInTerminal { req, .. }
            | ServerMsg::AgentTyped { req, .. }
            | ServerMsg::AgentWaited { req, .. }
            | ServerMsg::AgentEventsLine { req, .. }
            | ServerMsg::AgentEventsMissed { req, .. }
            | ServerMsg::Conversations { req, .. }
            | ServerMsg::ConversationHistory { req, .. }
            | ServerMsg::Conversation { req, .. }
            | ServerMsg::Artifact { req, .. }
            | ServerMsg::Artifacts { req, .. }
            | ServerMsg::Plugins { req, .. }
            | ServerMsg::PluginHelp { req, .. }
            | ServerMsg::LinkPreview { req, .. }
            | ServerMsg::PluginLogs { req, .. }
            | ServerMsg::PluginAction { req, .. }
            | ServerMsg::PluginEmbed { req, .. }
            | ServerMsg::PluginStream { req, .. }
            | ServerMsg::Builtins { req, .. }
            | ServerMsg::PageFiles { req, .. }
            | ServerMsg::BuiltinEdited { req, .. }
            | ServerMsg::Refresh { req, .. }
            | ServerMsg::PageState { req, .. }
            | ServerMsg::DirRecent { req, .. }
            | ServerMsg::DirList { req, .. }
            | ServerMsg::FsList { req, .. }
            | ServerMsg::DirRoots { req, .. }
            | ServerMsg::FilePeek { req, .. }
            | ServerMsg::Diagram { req, .. }
            | ServerMsg::AgentHomes { req, .. }
            | ServerMsg::Created { req, .. }
            | ServerMsg::PaneExit { req, .. }
            | ServerMsg::Clients { req, .. }
            | ServerMsg::Started { req, .. }
            | ServerMsg::TitleButtons { req, .. }
            | ServerMsg::Bookmarks { req, .. }
            | ServerMsg::Guidance { req, .. }
            | ServerMsg::GuidancePath { req, .. }
            | ServerMsg::PaneView { req, .. }
            | ServerMsg::PaneInfo { req, .. }
            | ServerMsg::PanesRunning { req, .. }
            | ServerMsg::Procs { req, .. }
            | ServerMsg::Opened { req, .. }
            | ServerMsg::PaneHome { req, .. }
            | ServerMsg::Console { req, .. }
            | ServerMsg::PaneShot { req, .. }
            | ServerMsg::PaneRendered { req, .. }
            | ServerMsg::PaneData { req, .. }
            | ServerMsg::LeaseClaimed { req, .. }
            | ServerMsg::StoreValue { req, .. }
            | ServerMsg::StoreValues { req, .. }
            | ServerMsg::StoreDeleted { req, .. }
            | ServerMsg::StoreUsage { req, .. }
            | ServerMsg::PaneRecorded { req, .. }
            | ServerMsg::Inspected { req, .. }
            | ServerMsg::Ok { req } => Some(*req),
            ServerMsg::ProcsSample { .. }
            | ServerMsg::PageData { .. }
            | ServerMsg::UsageChanged { .. }
            | ServerMsg::TitleButtonsChanged { .. }
            | ServerMsg::StripChanged { .. }
            | ServerMsg::ViewsChanged { .. }
            | ServerMsg::DevicesChanged { .. }
            | ServerMsg::TailnetChanged { .. }
            | ServerMsg::Paired { .. }
            | ServerMsg::DeviceConnected { .. }
            | ServerMsg::Agent { .. }
            | ServerMsg::AgentStateChanged { .. }
            | ServerMsg::StatusChanged { .. }
            | ServerMsg::PaneConsoleAppended { .. }
            | ServerMsg::AgentConfig { .. }
            | ServerMsg::AgentContext { .. }
            | ServerMsg::AgentCommands { .. }
            | ServerMsg::AgentFooter { .. }
            | ServerMsg::AgentNotice { .. }
            | ServerMsg::Toast { .. }
            | ServerMsg::ToastClear { .. }
            | ServerMsg::Stopping
            | ServerMsg::FileChanged { .. }
            | ServerMsg::FsChanged { .. }
            | ServerMsg::AgentTitle { .. }
            | ServerMsg::PermRequested { .. }
            | ServerMsg::Lease { .. }
            | ServerMsg::VoiceSaid { .. }
            | ServerMsg::VoiceGone { .. }
            | ServerMsg::PermResolved { .. }
            | ServerMsg::Spaces { .. }
            | ServerMsg::SpaceFocused { .. }
            | ServerMsg::PaneReload { .. }
            | ServerMsg::ArtifactGone { .. }
            | ServerMsg::WindowRequest { .. }
            | ServerMsg::InspectPane { .. }
            | ServerMsg::FeedStart { .. }
            | ServerMsg::FeedStop { .. }
            | ServerMsg::FeedInput { .. }
            | ServerMsg::RenderPane { .. } => None,
        }
    }
}

/// The bytes a terminal receives when the named key is pressed.
pub fn key_bytes(name: &str) -> Option<Vec<u8>> {
    let lower = name.to_lowercase();
    let fixed: Option<&[u8]> = match lower.as_str() {
        "enter" | "return" => Some(b"\r"),
        "tab" => Some(b"\t"),
        "esc" | "escape" => Some(b"\x1b"),
        "space" => Some(b" "),
        "backspace" => Some(b"\x7f"),
        "delete" | "del" => Some(b"\x1b[3~"),
        "up" | "arrowup" => Some(b"\x1b[A"),
        "down" | "arrowdown" => Some(b"\x1b[B"),
        "right" | "arrowright" => Some(b"\x1b[C"),
        "left" | "arrowleft" => Some(b"\x1b[D"),
        "home" => Some(b"\x1b[H"),
        "end" => Some(b"\x1b[F"),
        "pageup" | "pgup" => Some(b"\x1b[5~"),
        "pagedown" | "pgdn" => Some(b"\x1b[6~"),
        "f1" => Some(b"\x1bOP"),
        "f2" => Some(b"\x1bOQ"),
        "f3" => Some(b"\x1bOR"),
        "f4" => Some(b"\x1bOS"),
        "f5" => Some(b"\x1b[15~"),
        "f6" => Some(b"\x1b[17~"),
        "f7" => Some(b"\x1b[18~"),
        "f8" => Some(b"\x1b[19~"),
        "f9" => Some(b"\x1b[20~"),
        "f10" => Some(b"\x1b[21~"),
        "f11" => Some(b"\x1b[23~"),
        "f12" => Some(b"\x1b[24~"),
        _ => None,
    };
    if let Some(bytes) = fixed {
        return Some(bytes.to_vec());
    }
    if let Some(letter) = lower.strip_prefix("ctrl-").or_else(|| lower.strip_prefix("ctrl+")).and_then(|l| {
        let mut chars = l.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_ascii_lowercase() => Some(c),
            _ => None,
        }
    }) {
        return Some(vec![letter as u8 - b'a' + 1]);
    }
    (name.chars().count() == 1).then(|| name.as_bytes().to_vec())
}

/// One click, move or key a feed's watcher sends to the watched pane. Points are in the feed's
/// picture pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeedEvent {
    /// `move`, `down`, `up`, `click` or `key`.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    /// `left`, `right` or `middle`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// For `key`: `down` or `up`; absent for a press and release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub press: Option<String>,
}

/// A button its sender put on a toast.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToastButton {
    /// The client's own Focus pane, on the toast's pane.
    Focus,
    /// The client's own Close pane, which asks first.
    Close,
    Run {
        label: String,
        command: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<String>,
        /// The pane the sender runs in: the command's `WHEEL_PANE`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
    },
}

impl ToastButton {
    /// Why a toast cannot carry `buttons`, or nothing when it can.
    pub fn refusal(buttons: &[ToastButton], pane: Option<&str>) -> Option<&'static str> {
        if buttons.len() > 6 {
            return Some("a toast has at most 6 buttons");
        }
        buttons.iter().find_map(|button| match button {
            ToastButton::Focus | ToastButton::Close if pane.is_none() => Some("the focus and close buttons need a pane"),
            ToastButton::Run { label, command, .. } if label.trim().is_empty() || label.len() > 40 || command.trim().is_empty() || command.len() > 4000 => {
                Some("a command button needs a label of 1 to 40 bytes and a command of 1 to 4000 bytes")
            }
            _ => None,
        })
    }
}

/// How a toast reads: green news, an orange warning, a red error.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Notice,
    Warning,
    Error,
}

/// One line a browser pane's page wrote to its console, or an uncaught error or unhandled
/// promise rejection it raised.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConsoleEntry {
    /// Unix milliseconds, stamped by the page when the message was written.
    pub time: u64,
    /// `log`, `info`, `warn`, `error` or `debug`; uncaught errors and rejections are `error`.
    pub level: String,
    pub text: String,
    /// The script that wrote it, when the page knew.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

/// A window command, run by the Mac app, which owns the windows. Windows and spaces are named by
/// id or by name; the app resolves them and says which it could not find.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum WindowCommand {
    /// Every window with its spaces, and the background.
    Ls,
    /// Open a window, named `name`, holding `space` if one is given. Answers with its id.
    New {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
    },
    /// Name a window; an empty name clears it.
    Rename { window: String, name: String },
    /// Close a window: its session runs on with no window.
    Close { window: String },
    /// Put a space in a window.
    SpaceMove { space: String, to: String },
}

/// A device that paired with this daemon.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DeviceInfo {
    /// A tailnet device that was revoked and stays refused until it is removed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refused: bool,
    pub id: String,
    pub name: String,
    pub paired_ms: u64,
    /// When it last connected or disconnected; while `connected`, now.
    pub last_seen_ms: u64,
    /// Connections it has open now.
    pub connected: u32,
}

/// Where wheeld's tailnet node (`server.tailnet.enabled`, ADR-0062) stands.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TailnetState {
    /// The setting is off.
    #[default]
    Off,
    /// The node is connecting, or getting its first certificate: `url`, when set, answers once it has one.
    Starting,
    /// Nobody has logged the node in: `login_url` is where to do it.
    NeedsLogin,
    /// Logged in, waiting for a tailnet admin to approve the device.
    NeedsApproval,
    /// Serving https at `url`.
    Running,
    /// Not serving; `problem` says why.
    Failed,
}

/// The tailnet node as `status` and `remote_info` report it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TailnetInfo {
    #[serde(default)]
    pub state: TailnetState,
    /// `https://<node>.<tailnet>.ts.net`, while running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Where to log the node in. Told to local clients only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// A directory a space was made for, and when (unix ms).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecentDir {
    pub dir: String,
    pub opened_ms: u64,
}

/// What an agent's home folder holds, as `agent_homes` reads it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum HomeState {
    /// The folder holds data this agent keeps there (a login, settings or conversations).
    Valid,
    /// The folder exists and holds none: the agent starts a new login in it.
    Empty,
    /// Nothing is at the path: the agent creates the folder on first start.
    Missing,
    /// The path is a file, not a folder.
    NotFolder,
}

/// One candidate home folder and what is in it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentHome {
    pub path: String,
    pub state: HomeState,
}

/// Where a plugin's stored value lives: its scope id is a pane id, a space id, a folder's path,
/// or the plugin's own id.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum StoreScope {
    Pane,
    Space,
    Folder,
    Plugin,
}

impl StoreScope {
    /// The name the protocol and the store's table use.
    pub fn as_str(self) -> &'static str {
        match self {
            StoreScope::Pane => "pane",
            StoreScope::Space => "space",
            StoreScope::Folder => "folder",
            StoreScope::Plugin => "plugin",
        }
    }
}

/// One stored value. `value` is null for a secret value sent to a client. Times are Unix
/// milliseconds.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StoreEntry {
    pub key: String,
    pub value: serde_json::Value,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_after: Option<u64>,
    pub updated: u64,
}

/// What one plugin keeps in one scope: the number of values and the bytes of their JSON.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StoreUsageRow {
    pub plugin: String,
    pub scope: StoreScope,
    pub scope_id: String,
    pub values: u64,
    pub bytes: u64,
}

/// One subfolder in a `dir_list` reply.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(remote = "Self", tag = "phase", rename_all = "snake_case")]
pub enum AgentState {
    Starting,
    Ready,
    /// Working on a turn; `queued` more messages wait behind it.
    Busy {
        queued: usize,
    },
    /// The agent stopped; the daemon starts it again.
    Failed {
        message: String,
    },
    /// The conversation is being handed to another program (the Claude Code TUI): the agent is
    /// stopped, and the agent takes no messages.
    Switching,
    /// An agent pane's agent stopped too many times in a row before it was ready; the daemon no longer
    /// starts it, and the agent takes no messages. `message` is the last stop's reason.
    GaveUp {
        tries: u32,
        message: String,
    },
    /// A phase this build does not know; a newer daemon may send one. Only deserializing makes
    /// one, and serializing writes it back exactly as it arrived.
    #[serde(skip)]
    Unknown(UnknownTagged),
}

/// The phases `AgentState` knows, as they appear on the wire.
const AGENT_PHASES: &[&str] = &["starting", "ready", "busy", "failed", "switching", "gave_up"];

impl AgentState {
    /// The state's `phase` as it appears on the wire.
    pub fn phase(&self) -> &str {
        match self {
            AgentState::Starting => "starting",
            AgentState::Ready => "ready",
            AgentState::Busy { .. } => "busy",
            AgentState::Failed { .. } => "failed",
            AgentState::Switching => "switching",
            AgentState::GaveUp { .. } => "gave_up",
            AgentState::Unknown(raw) => raw.tag("phase"),
        }
    }
}

impl Serialize for AgentState {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            AgentState::Unknown(UnknownTagged(raw)) => raw.serialize(serializer),
            known => AgentState::serialize(known, serializer),
        }
    }
}

impl<'de> Deserialize<'de> for AgentState {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match UnknownTagged::read(deserializer, "phase", AGENT_PHASES)? {
            Ok(known) => AgentState::deserialize(known).map_err(serde::de::Error::custom),
            Err(unknown) => Ok(AgentState::Unknown(unknown)),
        }
    }
}

/// An `AgentEvent` or `AgentState` whose tag this build does not know, kept whole: a client that
/// meets one keeps the rest of the frame (the transcript, the layout) and ignores this one entry,
/// as WheelKit's `AgentEvent.other` and `AgentState.unknown` do.
#[derive(Debug, Clone, PartialEq)]
pub struct UnknownTagged(serde_json::Map<String, serde_json::Value>);

impl UnknownTagged {
    /// The value of the tag field `key` it arrived with.
    fn tag(&self, key: &str) -> &str {
        self.0.get(key).and_then(|v| v.as_str()).unwrap_or_default()
    }

    /// The object as a value to deserialize as a known variant when its `key` tag is one of
    /// `known`, or the object kept whole when its tag is a string nothing in `known` names.
    fn read<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
        key: &str,
        known: &[&str],
    ) -> Result<Result<serde_json::Value, UnknownTagged>, D::Error> {
        let raw = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
        match raw.get(key).and_then(|k| k.as_str()) {
            Some(tag) if known.contains(&tag) => Ok(Ok(serde_json::Value::Object(raw))),
            Some(_) => Ok(Err(UnknownTagged(raw))),
            None => Err(serde::de::Error::custom(format!("no string `{key}`"))),
        }
    }
}

/// An agent event with the moment the daemon recorded it, so a client can say how long a tool
/// has run or a thought took and still say it after a relaunch. On the wire `at` sits beside the
/// event's own fields.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StampedEvent {
    /// Milliseconds since the Unix epoch. Unset for history an agent replayed when it loaded a
    /// past conversation: the agent sends no times, so none is invented.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    #[serde(flatten)]
    pub event: AgentEvent,
}

/// The current time in milliseconds since the Unix epoch; 0 for a clock before it.
pub fn unix_ms_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl StampedEvent {
    /// The event, stamped with the current time.
    pub fn now(event: AgentEvent) -> StampedEvent {
        StampedEvent {
            at: Some(unix_ms_now()),
            event,
        }
    }

    /// The event with no time, for replayed history.
    pub fn unstamped(event: AgentEvent) -> StampedEvent {
        StampedEvent { at: None, event }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(remote = "Self", tag = "kind", rename_all = "snake_case")]
pub enum AgentEvent {
    /// A message the person sent, recorded the moment the daemon queues it. It may wait behind a
    /// turn still running; `turn_start` with the same `turn` says when it is taken up.
    User {
        turn: u64,
        text: String,
    },
    /// The agent started on the message queued as `turn`. Every `text`, `tool_call`,
    /// `tool_update` and `plan` after this one up to its `turn_end` or `error` belongs to that
    /// turn; `user` events for later messages and an `error` with no `turn` can arrive between.
    TurnStart {
        turn: u64,
    },
    /// A chunk of the agent's reply.
    Text {
        text: String,
    },
    /// A chunk of the agent's reasoning, merged like `text` in the stored transcript.
    Thought {
        text: String,
    },
    /// The agent's finished reply block reads `text`, which differs from the chunks it streamed
    /// for it (something such as a display hook rewrote the finished copy). `streamed` is those
    /// chunks joined, and is where the reply text ends: put `text` in its place. Never stored; the
    /// stored transcript already holds `text`.
    TextRevised {
        streamed: String,
        text: String,
    },
    /// The same for a block of the agent's reasoning, whose text ends with `streamed`.
    ThoughtRevised {
        streamed: String,
        text: String,
    },
    ToolCall {
        id: String,
        title: String,
        tool_kind: String,
        status: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        content: Vec<ToolContent>,
        /// What the call ran on when `title` is the agent's own description of it: a command's
        /// text, shown when the line opens.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    ToolUpdate {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        /// When present, replaces the call's whole content (an empty list clears it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<Vec<ToolContent>>,
        /// A finished command's exit status, when the harness reports one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
    },
    Plan {
        entries: Vec<PlanItem>,
    },
    /// The agent changed its own mode (`mode` is the new mode's id) and offers no `mode` config
    /// option to show it in; when it does, the change arrives as a `config_options` update instead.
    Mode {
        mode: String,
    },
    TurnEnd {
        turn: u64,
        stop_reason: String,
    },
    /// The message of `turn` was taken back before the agent answered it: its `user` event, and
    /// its `turn_start` if it had begun, are no longer part of the conversation. Never stored; a
    /// client that attaches later is never sent the message.
    Retract {
        turn: u64,
    },
    /// A reload of the agent's pane (`pane_reload`) asked while a turn ran or messages waited. It
    /// waits in the queue as a `user` message does, under its own `turn`, and is taken back
    /// (`agent_unsend`), run at once (`agent_send_now`) or cleared (`agent_clear_queue`) the same
    /// way. `text` says what it does: `Reload`, `Reload with` and each variable it sets, or
    /// `Switch to <folder>` when all it sets is the agent's home variable. Never
    /// stored: when its turn comes it is retracted and the pane's agent starts again, with the
    /// messages queued behind it.
    Reload {
        turn: u64,
        text: String,
    },
    /// The agent put a card in its transcript (`agent_card`): a pane or an artifact a client draws
    /// live in place of the row. Kept in the daemon's transcript only; the agent's own
    /// conversation does not hold it, so a reload from a saved conversation does not bring it
    /// back. `PROTOCOL_VERSION` 43.
    Card {
        card: CardRef,
    },
    /// A turn failed (`turn` set), or the agent process stopped (`turn` unset; the daemon restarts
    /// it, and the new process does not remember earlier turns).
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<u64>,
        message: String,
    },
    /// An event kind this build does not know; a newer daemon may send one. A client ignores it.
    /// Only deserializing makes one, and serializing writes it back exactly as it arrived.
    #[serde(skip)]
    Unknown(UnknownTagged),
}

/// The kinds `AgentEvent` knows, as they appear on the wire.
const AGENT_EVENT_KINDS: &[&str] = &[
    "user",
    "turn_start",
    "text",
    "thought",
    "text_revised",
    "thought_revised",
    "tool_call",
    "tool_update",
    "plan",
    "mode",
    "turn_end",
    "retract",
    "reload",
    "card",
    "error",
];

impl Serialize for AgentEvent {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            AgentEvent::Unknown(UnknownTagged(raw)) => raw.serialize(serializer),
            known => AgentEvent::serialize(known, serializer),
        }
    }
}

impl<'de> Deserialize<'de> for AgentEvent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match UnknownTagged::read(deserializer, "kind", AGENT_EVENT_KINDS)? {
            Ok(known) => AgentEvent::deserialize(known).map_err(serde::de::Error::custom),
            Err(unknown) => Ok(AgentEvent::Unknown(unknown)),
        }
    }
}

/// What a tool call produced or proposes, as the agent reported it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolContent {
    Text {
        text: String,
    },
    /// A file change; `old_text` is unset for a new file.
    Diff {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old_text: Option<String>,
        new_text: String,
    },
    /// A content type this build does not know; a newer daemon may send one.
    #[serde(other)]
    Unknown,
}

/// What a `card` transcript item shows. wheeld checks the name when the card is posted and
/// writes the artifact's scope and space beside it, so a client opens the same page the agent
/// named. The pane may close later, and a client then says so. An artifact card's page ends
/// with its agent or once the agent has 8 newer artifact cards, and then answers 404.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CardRef {
    /// A pane, by id, in any space.
    Pane { pane: String },
    /// An artifact: `space` is the space whose project holds a `project` artifact, unset for a
    /// `machine` one. `id` is the page's id: a client opens it as it opens a web pane's, under
    /// `/artifacts/<id>/`, and every page endpoint answers for it while wheeld runs.
    Artifact {
        id: String,
        name: String,
        scope: ArtifactScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space: Option<String>,
    },
    /// A card type this build does not know; a newer daemon may send one.
    #[serde(other)]
    Unknown,
}

/// A step of an agent's work; `status` is `pending`, `in_progress` or `completed`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlanItem {
    pub content: String,
    pub status: String,
}

/// What `agent_steps` does to an agent's steps.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum StepsChange {
    /// A new list in place of the old one, with step `at` (from 1) in progress and those before
    /// it done.
    Set { steps: Vec<String>, at: usize },
    /// The step in progress is done and the next one begins; after the last, every step is done.
    Next,
    /// Every step is done.
    Done,
    /// No list.
    Clear,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PermInfo {
    pub id: String,
    /// Who is asking: an agent pane's agent name, or the pane whose artifact wants to run its refresh
    /// command.
    pub agent: String,
    /// What is to be done: the tool call as the agent described it, or the command a refresh would
    /// run, with the artifact it belongs to and the directory it would run in.
    pub title: String,
    pub options: Vec<PermOption>,
    /// The agent's id for the tool call this request gates. A refresh command's request has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call: Option<String>,
    #[serde(flatten)]
    pub why: PermWhy,
}

/// What an agent said about a request beyond the call itself, and what "Always allow" would do.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PermWhy {
    /// The agent's one-line reason for the call: the request's `description`, else the tool
    /// input's own (Claude Code's Bash input has one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Why the agent had to ask at all: Claude Code's `decision_reason`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_reason: Option<String>,
    /// The path that triggered the request: Claude Code's `blocked_path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_path: Option<String>,
    /// The rule an `allow_always` answer adds (`Bash(ls:*)`), shown before it is pressed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub always_rule: Option<String>,
    /// What made the harness ask, as it named it: Claude Code's `decision_reason_type` (`hook`,
    /// `rule`, `mode`, `workingDir`, `safetyCheck`, `classifier`, ...). Unset when it said nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
    /// For a `hook` trigger: the hook event (`PreToolUse`) and where its settings came from
    /// (`settings`, a plugin): Claude Code's `decision_reason_hook_event` and `_source`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_event: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_source: Option<String>,
    /// The subagent that asked, when it was not the pane's own agent: Claude Code's `agent_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
    /// For a file edit or write: the file and the text it replaces and puts in, so a client draws a diff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<PermEdit>,
    /// For an MCP tool: the server, the tool and its arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<Box<PermMcp>>,
}

/// An MCP tool call a request asks for. Nothing of the server's config but its host is here:
/// headers, tokens, environment and command arguments never leave wheeld.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PermMcp {
    /// The server's name as the agent lists it (`claude.ai Gmail`), else as the tool's name has it.
    pub server: String,
    /// The tool's name on that server.
    pub tool: String,
    /// The agent's short label for the call, when it sent one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// The host of a remote server's address, with no path or query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Where the server was set up, as the agent names it: `claudeai`, `user`, `project`, ...
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// The server is a command wheeld's machine runs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub command: bool,
    /// The tool's own annotation says it changes nothing. A claim of the server's, shown only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// The call's arguments, in the order the agent gave them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<PermArg>,
    /// Arguments past the most a request carries.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more_args: u64,
    /// The path on wheeld's HTTP address holding the server's logo, when it may have one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// One argument of an MCP call.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PermArg {
    pub name: String,
    /// Characters the size cap cut from the end of `name`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub name_cut: u64,
    /// A string as it is, `true`, `false`, a number, or a list or object as indented JSON.
    pub value: String,
    /// `text`, `bool`, `number`, `json` or `null`.
    pub kind: String,
    /// Characters the size cap cut from the end of `value`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cut: u64,
}

/// One file change a request asks for: `old` is empty for a new file.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PermEdit {
    pub path: String,
    pub old: String,
    pub new: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PermOption {
    pub id: String,
    pub name: String,
    /// allow_once, allow_always, reject_once or reject_always, or `answer` for a choice that
    /// answers a question the agent asked.
    pub kind: String,
    /// For an option that answers a question: the option's own description, one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TermInfo {
    pub id: String,
    pub pid: Option<u32>,
    pub cwd: String,
    pub cols: u16,
    pub rows: u16,
    pub alive: bool,
}

/// One of the two directories a web pane watches. Both send the same `pane_reload`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum WatchRole {
    /// The artifact's own folder, whose files the pane serves as read-only static content.
    Artifact,
    /// The pane's own data directory, served under the reserved `data/` prefix of its URL.
    Data,
}

/// One directory a web pane watches, and which artifact the pane shows.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WatchInfo {
    pub pane: String,
    /// Which of the pane's two roots this watch is on.
    pub role: WatchRole,
    pub scope: ArtifactScope,
    /// The artifact's name.
    pub name: String,
    /// The directory this watch is of: the folder the daemon resolved the artifact to, or the
    /// pane's own data directory.
    pub dir: String,
    /// The path the watch is on: the folder itself, or while `waiting` the nearest folder above it
    /// that exists. None while the watch could not be set; the daemon retries every second.
    pub watching: Option<String>,
    /// The folder does not exist; the watch moves onto it once it appears.
    pub waiting: bool,
}

/// A named, ordered group of spaces (ADR-0021). Every space is in exactly one session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionInfo {
    pub id: String,
    pub name: String,
    /// The ids of its spaces, in order.
    pub spaces: Vec<String>,
}

/// What one window of a client shows.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WindowView {
    pub window: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,
}

/// One attached client and what each of its windows shows.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClientInfo {
    /// `mac`, or the paired device's name, or `local`.
    pub client: String,
    /// The connection's address, which tells two clients of one kind apart.
    pub connection: String,
    pub windows: Vec<WindowView>,
}

/// One pane whose close would stop a running process.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunningPane {
    pub pane: String,
    /// The agent's harness (`claude`, `codex`, `pi`) when `agent`, else the program's file name.
    pub name: String,
    #[serde(default)]
    pub agent: bool,
    /// The agent is in a turn or has background tasks.
    #[serde(default)]
    pub working: bool,
}

/// One project's workspace: a directory and a split tree of panes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpaceInfo {
    pub id: String,
    pub name: String,
    /// Someone gave the space its name (`space_rename`, or `name` on creation): it stays. Until
    /// then the name is the folder of the first pane, kept current as that folder changes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub renamed: bool,
    pub root: Node,
    /// The highest status among its panes; none when no pane runs an agent. Filled in only in
    /// the layout listing (`status`) and never saved: `status_changed` carries changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<PaneStatus>,
    /// Panes popped out of the grid (a floating window over it, always visible). Each is its own
    /// split tree, splittable like the grid; one that loses its last pane is gone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub popped: Vec<Node>,
    /// Where each pane's floating window sits over the grid, by pane id: set by `pane_set_frame`
    /// (an agent's `wheel pane place`, a person's drag). Every pane of a popped tree carries its
    /// tree's frame. Kept while a pane visits the grid or the tray, so popping it out again puts
    /// it back; dropped when the space no longer holds the pane. A popped pane with no entry
    /// draws where its client cascades it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub frames: std::collections::BTreeMap<String, PaneFrame>,
    /// Panes in the space's tray, each a single pane leaf: running, shown nowhere, in the order
    /// they were backgrounded. Backgrounding is per pane, even out of a popped tree.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub backgrounded: Vec<Node>,
    /// The space sends no pushes (`space_push`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
}

/// A floating pane's window, in points from the top left of its space's body (the grid's area).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct PaneFrame {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl PaneFrame {
    /// Read `x,y,w,h`; none for anything else, or a width or height that is not above zero.
    pub fn parse(text: &str) -> Option<Self> {
        let parts: Vec<f64> = text.split(',').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
        let [x, y, w, h] = parts[..] else { return None };
        Some(Self { x, y, w, h }).filter(Self::valid)
    }

    /// Every number finite, and a width and height above zero.
    pub fn valid(&self) -> bool {
        [self.x, self.y, self.w, self.h].iter().all(|v| v.is_finite()) && self.w > 0.0 && self.h > 0.0
    }
}

/// Where a pane is in its space: in the grid, popped out, or in the tray.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PaneSite {
    Grid,
    Popped,
    Backgrounded,
}

impl PaneSite {
    pub fn name(self) -> &'static str {
        match self {
            PaneSite::Grid => "grid",
            PaneSite::Popped => "popped",
            PaneSite::Backgrounded => "backgrounded",
        }
    }
}

impl SpaceInfo {
    /// Every tree the space holds: the grid, then each popped tree, then each tray leaf.
    pub fn trees(&self) -> impl Iterator<Item = &Node> {
        std::iter::once(&self.root)
            .chain(self.popped.iter())
            .chain(self.backgrounded.iter())
    }

    /// The directory of `pane`, in whichever of the space's trees it sits.
    pub fn pane_cwd(&self, pane: &str) -> Option<&str> {
        self.trees().find_map(|t| t.leaf_cwd(pane))
    }

    /// The directory of the space's first pane that has one: what names the space and where a
    /// request about the space as a whole (its artifact list) looks. The space has none of its own.
    pub fn first_cwd(&self) -> Option<&str> {
        self.trees().find_map(Node::first_cwd)
    }

    pub fn trees_mut(&mut self) -> impl Iterator<Item = &mut Node> {
        std::iter::once(&mut self.root)
            .chain(self.popped.iter_mut())
            .chain(self.backgrounded.iter_mut())
    }

    /// Where `pane` is, or none when the space does not hold it.
    pub fn site_of(&self, pane: &str) -> Option<PaneSite> {
        let holds = |node: &Node| node.holds(pane);
        if holds(&self.root) {
            Some(PaneSite::Grid)
        } else if self.popped.iter().any(holds) {
            Some(PaneSite::Popped)
        } else if self.backgrounded.iter().any(holds) {
            Some(PaneSite::Backgrounded)
        } else {
            None
        }
    }
}

/// The pane `pane` names in `spaces` and the pane whose content it shows: itself, or a mirror's
/// source. None when `pane` is in no space, or is a mirror whose source is gone or is itself a
/// mirror. Every reader of a pane's content (wheeld, the CLI, each client) resolves through this.
pub fn shown_pane<'a>(spaces: &'a [SpaceInfo], pane: &str) -> Option<(&'a str, &'a PaneKind)> {
    let find = |id: &str| {
        spaces
            .iter()
            .flat_map(|s| s.trees())
            .find_map(|t| t.leaf(id))
    };
    match find(pane)? {
        (_, PaneKind::Mirror { source, .. }) => match find(source)? {
            (_, PaneKind::Mirror { .. }) => None,
            shown => Some(shown),
        },
        shown => Some(shown),
    }
}

impl Node {
    /// The id and kind of the leaf `pane` in this tree.
    pub fn leaf(&self, pane: &str) -> Option<(&str, &PaneKind)> {
        match self {
            Node::Pane { id, kind, .. } => (id == pane).then_some((id.as_str(), kind)),
            Node::Split { a, b, .. } => a.leaf(pane).or_else(|| b.leaf(pane)),
        }
    }

    /// The directory of the leaf `pane` in this tree; none when it is not here or holds none.
    pub fn leaf_cwd(&self, pane: &str) -> Option<&str> {
        match self {
            Node::Pane { id, cwd, .. } => (id == pane).then_some(cwd.as_deref()).flatten(),
            Node::Split { a, b, .. } => a.leaf_cwd(pane).or_else(|| b.leaf_cwd(pane)),
        }
    }

    /// The directory of every leaf that holds one.
    pub fn cwds(&self) -> Vec<&str> {
        match self {
            Node::Pane { cwd, .. } => cwd.as_deref().into_iter().collect(),
            Node::Split { a, b, .. } => a.cwds().into_iter().chain(b.cwds()).collect(),
        }
    }

    /// The directory of the first leaf, left to right and top to bottom, that holds one.
    pub fn first_cwd(&self) -> Option<&str> {
        match self {
            Node::Pane { cwd, .. } => cwd.as_deref(),
            Node::Split { a, b, .. } => a.first_cwd().or_else(|| b.first_cwd()),
        }
    }

    /// Whether a pane `pane` is a leaf of this tree.
    pub fn holds(&self, pane: &str) -> bool {
        match self {
            Node::Pane { id, .. } => id == pane,
            Node::Split { a, b, .. } => a.holds(pane) || b.holds(pane),
        }
    }
}

/// What a pane or space asks of the person, highest rank first: a permission waits
/// (`needs_you`), an agent stopped and will not run again (`stopped`), a turn runs (`working`),
/// a turn ended and no client has shown the pane since (`done`), or the agent waits for a
/// message (`idle`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PaneStatus {
    /// `waiting` permission requests wait on a person; a space adds up its panes'. `reason` says
    /// what the agent waits on, in words, when the agent said (a terminal agent's hook: "Bash: rm
    /// -rf build"); a space carries the first of its panes' reasons.
    NeedsYou {
        waiting: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// The agent failed or gave up after repeated crashes; `reason` is its failure message when it
    /// gave one ("agent ended"). A space carries its first stopped pane's.
    Stopped {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// A turn runs. `progress` is how far along it is, 0 to 100, when a program in a terminal
    /// said (OSC 7501 or OSC 9;4); a space carries its first working pane's.
    Working {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        progress: Option<u8>,
        /// What an agent pane's agent is doing, in one line: its latest reply this turn, else the
        /// call it runs, thinking, or waiting for the model. A space carries its first working
        /// pane's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        /// The kind of work `note` names while it says what the agent is doing right now:
        /// `model`, `thinking`, `writing`, or a call's `run`, `look`, `edit`, `net` or `agent`.
        /// None when `note` is the agent's own reply.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        phase: Option<String>,
    },
    /// A turn ended after the last time any client showed the pane; showing it makes it `idle`.
    Done,
    Idle,
}

impl PaneStatus {
    fn rank(&self) -> u8 {
        match self {
            PaneStatus::NeedsYou { .. } => 4,
            PaneStatus::Stopped { .. } => 3,
            PaneStatus::Working { .. } => 2,
            PaneStatus::Done => 1,
            PaneStatus::Idle => 0,
        }
    }

    /// The status of a space whose panes have `statuses`: the highest by rank, with every
    /// pane's waiting count added when that is `needs_you`. None when no pane has one.
    pub fn of_space(statuses: impl IntoIterator<Item = PaneStatus>) -> Option<PaneStatus> {
        let mut top: Option<PaneStatus> = None;
        let mut waiting = 0;
        let mut first_reason = None;
        for status in statuses {
            if let PaneStatus::NeedsYou { waiting: n, reason } = &status {
                waiting += n;
                if first_reason.is_none() {
                    first_reason = reason.clone();
                }
            }
            if top.as_ref().is_none_or(|t| status.rank() > t.rank()) {
                top = Some(status);
            }
        }
        match top {
            Some(PaneStatus::NeedsYou { .. }) => Some(PaneStatus::NeedsYou {
                waiting,
                reason: first_reason,
            }),
            other => other,
        }
    }
}

/// What a coding agent running in a terminal pane reports about itself.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReportedStatus {
    /// The agent waits on a permission only the person can give.
    NeedsYou,
    /// A turn runs.
    Working,
    /// The agent waits for a message.
    Idle,
}

/// Which app a client connection is: the Mac app or the iPhone app. A client says it in its
/// `render_offer`; how the connection authenticated says nothing about it, since a Mac attached
/// to a remote wheeld is a paired device too.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    Mac,
    Phone,
}

/// What a tracker calls an item an agent works on.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkKind {
    Bead,
    Issue,
    Pr,
}

/// One item an agent says it works on: a bead id, an issue number or a pull request number.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkItem {
    pub kind: WorkKind,
    pub id: String,
}

/// The step the work is at.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkStage {
    Plan,
    Edit,
    Build,
    Verify,
    Review,
    Gate,
}

/// What an agent declares about its pane's work. Any tracker, or none: Wheel only keeps it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PaneWork {
    #[serde(default)]
    pub items: Vec<WorkItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<WorkStage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The most characters a pane's name or title keeps; the rest is cut, since every change to
/// either goes to every client in the layout.
pub const PANE_NAME_CHARS: usize = 200;

/// A split tree, after Ghostty's: every leaf is a pane, every inner node splits its area in two.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "node", rename_all = "snake_case")]
// A layout holds a few dozen nodes, and boxing `kind` would change every match on a pane.
#[allow(clippy::large_enum_variant)]
pub enum Node {
    Pane {
        id: String,
        /// Filled in only in the layout listing (`status`), like an agent pane's `state`: never
        /// saved, and never in the layout broadcast, where `status_changed` carries it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<PaneStatus>,
        /// What the agent in this pane says it is working on (`work_set`). Saved with the pane;
        /// gone when the pane closes or changes kind.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        work: Option<Box<PaneWork>>,
        /// The name a person or an agent gave the pane (`pane_rename`). Saved with the pane, kept
        /// when it changes kind; a client shows it over `title` and the kind.
        /// On the wire as `pane_name`: the kind's own fields sit beside it, and a web pane's
        /// artifact is `name`.
        #[serde(rename = "pane_name", default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// The title the pane's program set: a terminal's OSC 0/2 title, an agent pane's
        /// conversation title, a plugin pane's `title` in its manifest. Live: wheeld drops it on
        /// restore and the program sets it again.
        #[serde(rename = "pane_title", default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// The pane sends no push of its own (`pane_push`). Saved with the pane, kept when it
        /// moves or changes kind.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        quiet: bool,
        /// A client keeps the pane's page loaded while no window shows it (`pane_pin`). Saved
        /// with the pane, kept when it moves or changes kind.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pinned: bool,
        /// The directory the pane is in, whatever its kind: a terminal's live shell directory, the
        /// directory an agent runs in, the folder an artifact or plugin pane was opened from, the
        /// folder a Files pane shows; a browser or empty pane holds the one it inherited. The
        /// space has none of its own. None only in a pane a newer or older build saved without one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(flatten)]
        kind: PaneKind,
    },
    Split {
        id: String,
        axis: Axis,
        /// The share of the split `a` takes.
        ratio: f64,
        /// Someone put the divider where it is (`split_ratio`): it stays there as panes open
        /// and close, until `space_equalize`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        placed: bool,
        a: Box<Node>,
        b: Box<Node>,
    },
}

/// `horizontal` puts `a` left of `b`; `vertical` puts `a` above `b`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    Horizontal,
    Vertical,
}

/// Where `pane_move` puts a pane.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MoveTarget {
    /// On the `dir` side of `pane`, which may be in any space; both trees are balanced.
    Beside { pane: String, dir: Dir },
    /// At the end of `space`: a new split of the whole space, the moved pane on the right.
    End { space: String },
    /// In a new space, made after the pane's own in the space order, named like `space_create`
    /// names one and in the pane's space's directory. With `focus`, every client is asked to show it.
    NewSpace {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        focus: bool,
    },
}

/// Which side of a pane a split puts the new pane on.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

/// Whether `value` is a page a pane may point at: an `http` or `https` URL with a host, a `file`
/// URL naming an absolute path on this machine (`file:///…`, or `file://localhost/…`), or
/// `about:blank`. The scheme is matched without case, as schemes are; a host that is only
/// userinfo or only a port is no host. Everything else — `data:`, `javascript:`, a file on
/// another host, a bare word, a URL with whitespace in it — is something a web view cannot load
/// or should never be pointed at, and is refused wherever it arrives: a caller's request, a
/// setting in a `wheel.toml`, or a pane in a saved layout.
pub fn page_allowed(value: &str) -> bool {
    let value = value.trim();
    if value.eq_ignore_ascii_case("about:blank") {
        return true;
    }
    if value.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    if let Some(path) = lower
        .strip_prefix("file://localhost")
        .or_else(|| lower.strip_prefix("file://"))
    {
        return path.starts_with('/') && path.len() > 1;
    }
    let Some(rest) = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
    else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // `user@host`, `host:port` and `user@host:port` all name a host; `:80`, `user@` and `@` do not.
    let host = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    !host.split(':').next().unwrap_or_default().is_empty()
}

/// The page a person means by `text`, typed into a browser pane's address field, or why it is
/// none; `home` is the directory `~` stands for. A path starting with `/` or `~` is that file on
/// this machine. Text with a scheme is that URL as typed, so `mailto:` or `ftp://` is refused
/// rather than read as a host; `localhost:3000` has no scheme, only a port. Anything else is a
/// web address and gets `https://`. Whatever comes out passes [`page_allowed`], so typed text
/// reaches no page a request, a setting or a saved layout could not.
pub fn page_typed(text: &str, home: &str) -> Result<String, String> {
    let text = text.trim();
    let path = match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => Some(format!("{home}{rest}")),
        // `~bob/x` is another user's home, which `home` is not.
        Some(_) => return Err(format!("{text:?} isn't a web address or a file path")),
        _ if text.starts_with('/') => Some(text.to_string()),
        _ => None,
    };
    let page = match path {
        Some(path) => format!("file://{}", percent_encode(&path)),
        None => {
            let url = match has_scheme(text) {
                true => text.to_string(),
                false => format!("https://{text}"),
            };
            // Whitespace after the host is part of a path or query, and is sent as a browser
            // sends it; any before is no address at all, which `page_allowed` refuses.
            let host_end = url.find("://").map_or(url.len(), |at| {
                url[at + 3..]
                    .find(['/', '?', '#'])
                    .map_or(url.len(), |i| at + 3 + i)
            });
            let (front, back) = url.split_at(host_end);
            let mut out = front.to_string();
            for c in back.chars() {
                match c.is_whitespace() {
                    true => out.push_str(&percent_encode(c.encode_utf8(&mut [0; 4]))),
                    false => out.push(c),
                }
            }
            out
        }
    };
    match page_allowed(&page) {
        true => Ok(page),
        false => Err(format!("{text:?} isn't a web address or a file path")),
    }
}

/// Whether `text` starts with a URL scheme (`mailto:`, `https:`) rather than a host and a port
/// (`localhost:3000`).
fn has_scheme(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once(':') else {
        return false;
    };
    let is_scheme = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    let port = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let is_port = !port.is_empty() && port.chars().all(|c| c.is_ascii_digit());
    is_scheme && !is_port
}

/// `path` with every byte a URL path cannot carry as itself written `%XX`.
pub fn percent_encode(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~!$&'()*+,;=:@".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// What an agent's status line and header show besides its context and controls. The daemon reads
/// the directory from where the agent runs, the branch and changes from git there, the background
/// tasks from the agent's own list of them, and each zone's text from its command; clients only
/// show it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentFooter {
    /// The directory the agent works in.
    pub directory: String,
    /// The branch checked out there; none outside a repository or on a detached head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Lines added and removed against HEAD in the working tree, untracked files not counted.
    #[serde(default)]
    pub added: u32,
    #[serde(default)]
    pub removed: u32,
    /// The running background tasks, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<BackgroundTask>,
    /// The background tasks that have ended, newest first, at most [`FINISHED_TASKS`] of each kind; each
    /// carries its `end`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub finished: Vec<BackgroundTask>,
    /// The steps the agent lists for its work, in order: what `agent_steps` or the agent's own
    /// `plan` event last set. A finished list goes when the next message starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<PlanItem>,
    /// Whether the agent stops one running task on request (`task_stop`); Claude Code does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stops_tasks: bool,
    /// The config directory the agent runs with (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`,
    /// `PI_CODING_AGENT_DIR`); none when it runs with the agent's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<String>,
    /// The home folder on wheeld's machine, which the footer writes `~`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_home: Option<String>,
    /// The name of the login the agent runs under, sent while its harness has two or more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// What pays for that login, from its usage reading; for pi, the provider of its model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing: Option<String>,
    /// What the `[chat.footer]` command printed, drawn under the composer in place of the
    /// built-in items; none while no command is set (ADR-0035).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer_zone: Option<ZoneText>,
    /// The items document of the plugin pane `chat.footer.artifact` names, as its feed gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<String>,
    /// What the `[chat.header]` command printed, drawn right of the pane's title; none while no
    /// command is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_zone: Option<ZoneText>,
}

/// What a space's `[strip] command` last printed: the window's bottom row draws `line`
/// with its ANSI colours.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StripText {
    pub space: String,
    pub command: String,
    /// The last non-empty line the command printed, ANSI escapes kept; when it printed nothing
    /// and failed, could not start or ran too long, why, so the row says it.
    pub line: String,
    /// The items document of the plugin pane `strip.artifact` names, in place of a command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<String>,
    /// The command's exit status; none when it did not start, ran too long or was killed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    /// How many times it has run since wheeld started or the command last changed.
    pub runs: u64,
}

/// The lines a zone command printed, ANSI escapes kept, and how many lines the zone reserves
/// whatever was printed, so what is under or beside it never moves.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ZoneText {
    pub lines: Vec<String>,
    pub reserve: u32,
}

/// One background task an agent has running, with only what the agent's own events say about it:
/// Claude Code's `background_tasks_changed`, `task_started`, `task_progress` and the tool call
/// that started it; Codex's in-progress `commandExecution` items and their output deltas.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackgroundTask {
    /// The agent's id for the task (Claude Code's `task_id`, Codex's item id).
    pub id: String,
    pub kind: TaskKind,
    /// The agent's one-line description of it; for Codex, the command.
    pub name: String,
    /// The command a shell runs, or the brief an agent was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// The transcript tool call that started it, so a client can mark that row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    /// When wheeld first heard of it, unix ms.
    pub started_ms: u64,
    /// The file the agent writes the task's output to, when it names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_path: Option<String>,
    /// The last lines of output, at most eight, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tail: Vec<String>,
    /// Bytes of output so far.
    #[serde(default)]
    pub output_bytes: u64,
    /// Why the output file named for the task could not be read, or that none was named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_error: Option<String>,
    /// How far along the task says it is, 0 to 100: the last progress code (`OSC 9;4`) in its
    /// output. None for a task that printed none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    /// When output last grew, unix ms; none before any output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_output_ms: Option<u64>,
    /// A subagent's progress as the agent reports it: tool calls made, the last tool's name and
    /// tokens used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_uses: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    /// The agent's one-line status for the task's row, when it sends one (a subagent's progress
    /// summary, an MCP task's status message).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// A workflow's phases in order, the ones with no agent yet included.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub phases: Vec<String>,
    /// A workflow's agents in the order it started them, each with its state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<TaskStep>,
    /// How it ended; none while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<TaskEnd>,
}

/// How many ended background tasks of each kind an agent's footer keeps.
pub const FINISHED_TASKS: usize = 20;

/// How a background task ended, as the agent reported it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskEnd {
    pub status: TaskStatus,
    /// A command's exit code, when the agent gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// When wheeld heard it ended, unix ms.
    pub ended_ms: u64,
}

/// What a background task's end was.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Completed,
    Failed,
    /// Stopped before it finished, by the person or the agent.
    Stopped,
    /// It left the agent's list with no word of how.
    #[default]
    Ended,
}

/// What a background task is: a command whose output goes to a file, or work an agent reports
/// progress on (a subagent, a workflow, a remote agent).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    #[default]
    Shell,
    Agent,
}

/// One agent a workflow runs: its label, the phase it belongs to and how far it got.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskStep {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    pub state: StepState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    /// The model the agent runs, as the workflow names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// When the agent started, unix ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<u64>,
    /// How long it ran, once it has ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// How far a workflow's agent got.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    /// Waiting for a slot to start in.
    #[default]
    Queued,
    Running,
    Done,
    Failed,
}

/// How full an agent's context window is, as the agent last reported it: tokens in the
/// conversation out of the window's size. The daemon takes it from the agent's usage updates and
/// clients only show it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextUse {
    pub used: u64,
    pub size: u64,
}

impl ContextUse {
    /// The share of the window in use, 0 to 100 and over, rounded; 0 for a window of no size.
    pub fn percent(&self) -> u64 {
        if self.size == 0 {
            return 0;
        }
        let (used, size) = (u128::from(self.used), u128::from(self.size));
        ((used * 100 + size / 2) / size) as u64
    }
}

/// One reading of an account's usage: every rate-limit window the provider's answer carried, and
/// none it left out (protocol 32). Percentages are of the plan's limit, 0 to 100 and over.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageReading {
    /// The windows in the order the provider listed them: an idle Claude account has no 5-hour
    /// window, a Codex Pro Lite account has one weekly window.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<UsageWindow>,
    /// What pays for the account: the plan's name (`Max 20x`, `Plus`), or the billing kind when
    /// no plan limits apply (`API billing`, `Bedrock`, `Vertex`, `API`); None when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing: Option<String>,
    /// Whether extra usage (paid use past the plan's limits) is on; None when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_usage: Option<bool>,
    /// The account's email; None when the profile could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// When wheeld read it, in milliseconds since the Unix epoch.
    pub read_at: u64,
}

/// One rate-limit window of a reading. Its id names the window in `usage.meters`
/// (`<agent>:<id>:<meter|full>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageWindow {
    /// Named by the window's length (`5h`, `weekly`, `3d`), with a model-scoped limit's model
    /// after it (`weekly-fable`).
    pub id: String,
    /// What a row calls it: `5-hour`, `Weekly`, `Weekly Fable`.
    pub label: String,
    pub pct: f64,
    /// When the window resets, RFC 3339 as the provider wrote it; None when it gave none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
    /// The window's length in seconds; None when the provider gave none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_secs: Option<u64>,
}

/// How much of one window the strip draws, from `usage.meters`; a window not listed is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageMeterLevel {
    /// The bar and its percentage.
    Meter,
    /// The bar, its percentage, the pace tick and the reset time.
    Full,
}

/// One `usage.meters` entry: a window of every login of one harness, and how much of it to draw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageMeter {
    pub agent: String,
    pub window: String,
    pub level: UsageMeterLevel,
}

fn default_harness() -> String {
    "claude".into()
}

/// How the daemon's lines are reaching the log store.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LogShipping {
    /// The push URL in force; empty when shipping is off.
    pub url: String,
    /// `off` (no URL), `waiting` (a URL, and no push to it yet), `ok` (the last push was
    /// accepted) or `failing` (the last push failed or was refused; `error` says why).
    pub state: String,
    /// When a push was last accepted, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ok_ms: Option<u64>,
    /// Bytes written on this machine that the store does not have yet.
    pub waiting_bytes: u64,
    /// Why the last push failed; None once one succeeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The PATH wheeld runs with and hands every terminal and agent it starts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LoginPath {
    pub path: String,
    /// Where it came from, as a sentence: the login shell, or the environment wheeld started in.
    pub how: String,
    /// Why the login shell gave no PATH when wheeld asked it for one; None when it gave one or
    /// wheeld did not ask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// Where this daemon runs from and which guarded folders it can open. macOS charges a daemon's
/// access to the app that owns it and shows no prompt for a background process, so a folder the
/// person never granted fails with "Operation not permitted" and nothing says why.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostAccess {
    /// The running program's path (`current_exe`), which an app compares with the wheeld its own
    /// bundle carries: launchd keeps running a binary after a deploy replaced the app around it.
    pub exe: String,
    /// The hash of the source this wheeld was built from (`WHEELD_SOURCE_HASH`, 16 hex digits).
    /// An app compares it with the bundled wheeld's to tell whether a restart changes the server.
    #[serde(default)]
    pub source: String,
    /// This wheeld's id: a random UUID written to `server-id` in its support directory on first
    /// start, never changed after (ADR-0057). Clients key a server by it.
    #[serde(default)]
    pub id: String,
    /// The server's name for people: the `server.name` setting, or the hostname when it is empty.
    #[serde(default)]
    pub name: String,
    /// The macOS system colour of the server's mark: the `server.color` setting, or one picked by
    /// the id when it is empty.
    #[serde(default)]
    pub color: String,
    /// The icon of the server's mark: the `server.icon` setting, empty for the platform's own glyph.
    #[serde(default)]
    pub icon: String,
    /// `<os>_<arch>` in Go's words, such as `darwin_arm64` or `linux_amd64`.
    #[serde(default)]
    pub platform: String,
    /// The source hash of the version a deploy staged beside this wheeld and `server_update`
    /// would run; None on a host that stages none (a Mac). Equal to `source` once it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<String>,
    /// The process id. A restart that re-executes wheeld in place keeps it.
    #[serde(default)]
    pub pid: u32,
    /// The terminals this wheeld took over from the one that re-executed into it, still running;
    /// 0 for a wheeld that started fresh.
    #[serde(default)]
    pub terms_carried: u32,
    /// The largest file this wheeld takes as an upload, in MB (`uploads.file_limit`); 0 from a
    /// server that predates it.
    #[serde(default)]
    pub upload_limit_mb: u32,
    /// One row per folder, in a fixed order.
    pub folders: Vec<FolderAccess>,
}

/// Whether the daemon can list one folder macOS guards.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FolderAccess {
    pub path: String,
    /// True only once a look at the folder ended with no denial.
    pub allowed: bool,
    /// macOS has not answered yet: a permission prompt for the folder is open. `allowed` is false
    /// and `error` is None meanwhile.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waiting: bool,
    /// The error when it cannot; None when it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One agent as `status` lists it: its `agent.<name>.command` and `agent.<name>.home` settings and
/// where the program resolves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentInfo {
    pub name: String,
    /// The command as the setting holds it: a program, with any arguments of its own.
    pub command: String,
    /// The `agent.<name>.home` setting: the configuration directory the agent's panes run with.
    /// None when it is unset and the agent uses its own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<String>,
    /// The program's absolute path, when it was found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub found: bool,
    /// Why the program was not found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The skills in the agent's home, which a composer offers after the agent's skill prefix.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<SkillInfo>,
}

/// The voice agent speaking for the voiced agent (ADR-0059): its harness, model and process.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceAgentInfo {
    pub harness: String,
    pub model: String,
    pub pid: u32,
}

/// One of the person's guidance files: the one for every agent (`agent` unset) or for one agent.
/// `heading` is the line the brief puts before its text, `text` what the file holds now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GuidanceFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub heading: String,
    pub path: String,
    pub text: String,
}

/// Which end of the title row a `[[title.button]]` sits at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TitleSide {
    Left,
    Right,
}

/// One title-row button after the machine's and the project's `[[title.button]]` entries are
/// merged by `id` (ADR-0037). `hidden` with no `command` removes a built-in button of that id.
/// `icon`, `tip`, `tint`, `badge` and `enabled` are what the last `state` output set over the
/// entry's own `icon` and `tip`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TitleButtonInfo {
    pub id: String,
    pub side: TitleSide,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tip: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    pub enabled: bool,
    /// Whether a press runs something.
    pub has_command: bool,
    /// The file that set it: the project's, or this machine's when the project does not.
    pub origin: SettingOrigin,
}

/// One `[[bookmarks]]` entry: a page the browser pane's ⋯ lists, and the file that set it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookmarkInfo {
    pub title: String,
    pub url: String,
    pub origin: SettingOrigin,
}

/// One full-screen view a space offers (ADR-0064): a `[[view]]` of a plugin package the space can
/// use, from the package an id resolves to (project, then machine, then built-in). A client shows
/// it as a window mode beside Spaces and runs its script as a pane script, asking `plugin_source`
/// and reading feeds and invoking actions with `pane` set to `address`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewInfo {
    pub plugin: String,
    pub id: String,
    pub title: String,
    /// An SF Symbol name.
    pub icon: String,
    /// The feed (`<plugin>.<name>` or `wheel.<name>`) whose value (`dot`, `count`, `tint`) the
    /// client draws on the view's button without running its script.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    /// Where the package resolved.
    pub scope: PluginScope,
    /// What stands for a pane id in the ops a view's script sends: `view:<space>/<plugin>/<id>`
    /// ([`view_address`]).
    pub address: String,
}

/// The id a view of `space` uses where a pane script uses its pane id (`plugin_source`,
/// `feed_subscribe`, `plugin_action`).
pub fn view_address(space: &str, plugin: &str, view: &str) -> String {
    format!("view:{space}/{plugin}/{view}")
}

/// The space, plugin and view an address from [`view_address`] names; None for anything else.
pub fn parse_view_address(address: &str) -> Option<(&str, &str, &str)> {
    let mut parts = address.strip_prefix("view:")?.split('/');
    let (space, plugin, view) = (parts.next()?, parts.next()?, parts.next()?);
    (parts.next().is_none() && !space.is_empty() && !plugin.is_empty() && !view.is_empty())
        .then_some((space, plugin, view))
}

/// What stands for a pane id in the ops a window row's script sends (`plugin_source`,
/// `feed_subscribe`, `plugin_action`): `row:<space>/<plugin>/<pane>`, `pane` being the `[[pane]]`
/// entry whose `reads` and `actions` wheeld checks, as for a plugin pane.
pub fn row_address(space: &str, plugin: &str, pane: &str) -> String {
    format!("row:{space}/{plugin}/{pane}")
}

/// The space, plugin and `[[pane]]` an address from [`row_address`] names; None for anything else.
pub fn parse_row_address(address: &str) -> Option<(&str, &str, &str)> {
    let mut parts = address.strip_prefix("row:")?.split('/');
    let (space, plugin, pane) = (parts.next()?, parts.next()?, parts.next()?);
    (parts.next().is_none() && !space.is_empty() && !plugin.is_empty() && !pane.is_empty())
        .then_some((space, plugin, pane))
}

/// What stands for a pane id in the ops the script of an agent pane's footer sends: `footer:<pane>/<plugin>/<pane entry>`,
/// `<pane>` being the agent pane the footer sits under and the entry the `[[pane]]` whose `reads` and `actions` wheeld
/// checks, as for a plugin pane (ADR-0035).
pub fn footer_address(pane: &str, plugin: &str, entry: &str) -> String {
    format!("footer:{pane}/{plugin}/{entry}")
}

/// The agent pane, plugin and `[[pane]]` an address from [`footer_address`] names; None for anything else.
pub fn parse_footer_address(address: &str) -> Option<(&str, &str, &str)> {
    let mut parts = address.strip_prefix("footer:")?.split('/');
    let (pane, plugin, entry) = (parts.next()?, parts.next()?, parts.next()?);
    (parts.next().is_none() && !pane.is_empty() && !plugin.is_empty() && !entry.is_empty())
        .then_some((pane, plugin, entry))
}

/// What a pane script running on another server uses in place of a pane id to read a feed or
/// invoke an action of this server's machine plugin `plugin` through a client connected to both:
/// `plugin:<plugin>/<pane>`, `pane` being the `[[pane]]` entry whose `reads` and `actions` this
/// server checks.
pub fn plugin_address(plugin: &str, pane: &str) -> String {
    format!("plugin:{plugin}/{pane}")
}

/// The plugin and `[[pane]]` entry an address from [`plugin_address`] names; None for anything else.
pub fn parse_plugin_address(address: &str) -> Option<(&str, &str)> {
    let (plugin, pane) = address.strip_prefix("plugin:")?.split_once('/')?;
    (!plugin.is_empty() && !pane.is_empty() && !pane.contains('/')).then_some((plugin, pane))
}

/// One line of a merged stream. `arrived` is when wheeld read it and `occurred` the time the line
/// states, when it states one; both are Unix milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamLine {
    pub arrived: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred: Option<u64>,
    pub source: String,
    pub text: String,
}

impl StreamLine {
    /// The time the line is ordered and shown by: the stated one, else the arrival.
    pub fn time(&self) -> u64 {
        self.occurred.unwrap_or(self.arrived)
    }

    /// `<time, RFC 3339 UTC with ms> [<source>] <text>`.
    pub fn plain(&self) -> String {
        format!("{} [{}] {}", rfc3339_ms(self.time()), self.source, self.text)
    }

    /// `{occurred, arrived, source, text, time}`, both times RFC 3339 UTC with ms; `occurred` is
    /// the arrival when the line states no time, and `time` says which it is: `stated` or
    /// `arrived`.
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "occurred": rfc3339_ms(self.time()),
            "arrived": rfc3339_ms(self.arrived),
            "source": self.source,
            "text": self.text,
            "time": if self.occurred.is_some() { "stated" } else { "arrived" },
        })
    }
}

/// Unix milliseconds as RFC 3339 in UTC with milliseconds, `2026-10-29T15:04:05.123Z`.
pub fn rfc3339_ms(ms: u64) -> String {
    let stamp = i64::try_from(ms)
        .ok()
        .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    stamp.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// One source of a `[streams]` group as a listing shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamSourceInfo {
    pub name: String,
    /// `command` or `run`.
    pub kind: String,
    /// The shell command; empty when the entry has a problem that left it unread.
    #[serde(default)]
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tz: Option<String>,
    /// Why the source cannot run, when it cannot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// One `[streams]` group as `wheel stream ls` lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamGroupInfo {
    pub group: String,
    /// The file that set it: the project's, or this machine's when the project does not.
    pub origin: SettingOrigin,
    pub sources: Vec<StreamSourceInfo>,
    pub running: bool,
    /// The running instance's output file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// One started stream group, running or since stopped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamStatus {
    pub space: String,
    pub group: String,
    pub running: bool,
    /// Unix milliseconds.
    pub started_at: u64,
    pub sources: Vec<String>,
    /// The terminal pane each running `run` source opened, by source.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub panes: std::collections::BTreeMap<String, String>,
    /// How many lines the stream has emitted, including any no longer held in memory.
    pub lines: u64,
    pub file: String,
}

/// One skill an agent can run: the folder name under its `skills` directory and the one-line
/// description from its `SKILL.md`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillInfo {
    pub name: String,
    #[serde(default)]
    pub description: String,
}

/// One coding agent as the usage views list it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageAgent {
    /// `claude`, `codex`.
    pub id: String,
    pub name: String,
    /// Whether the `usage.agents` setting lists it, so the strip and the window show it.
    pub shown: bool,
    /// Whether wheel can read this agent's usage. When not, `why` says why: not installed, or
    /// installed with no reader.
    pub readable: bool,
    /// `not detected` or `can't read usage` reasons; None when the agent is readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// One entry per account this Mac is logged in to, in name order; empty while `readable` is false.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<UsageAccount>,
}

/// The folder an agent pane takes its login from (`CLAUDE_CONFIG_DIR`, or the agent's default
/// home) and the usage account read from that folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaneLogin {
    pub dir: String,
    /// None while no account's login lives in `dir`: the agent has no usage reader, or `dir` holds no login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<UsageAccount>,
}

/// Which login an agent pane runs under, as the `status` listing reports it (protocol 33): the
/// config directory the agent takes its login from and, from the usage reading of the account
/// whose login lives there, what pays for it and whose it is. Carried whatever `usage.labels`
/// says, so a script can say which login a pane uses; never saved with the layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentLogin {
    /// The agent's config directory: the one its running agent was started with, else the
    /// `agent.<name>.home` setting, else the agent's default (`~/.claude`, `~/.codex`).
    pub home: String,
    /// The reading's `billing` (`Max 20x`, `API`); None while no reading names a login in `home`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing: Option<String>,
    /// The reading's `email`; None while no reading names a login in `home`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

/// One account of a coding agent and its reading. Several logins of one account are one entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageAccount {
    /// Stable while the account stays logged in: the start of the account's id.
    pub id: String,
    /// The config directory the login lives in (`.claude-work`), or the plan and a masked email
    /// when no directory matched.
    pub name: String,
    /// Every config directory whose login belongs to this account, as absolute paths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dirs: Vec<String>,
    pub usage: UsageInfo,
}

/// Everything the usage strip and window show: the agents, the metered windows and the labels.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageBoard {
    pub agents: Vec<UsageAgent>,
    /// The `usage.meters` setting's entries, in the order the strip draws them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meters: Vec<UsageMeter>,
    /// The `usage.labels` setting's entries: `billing`, `folder`, `email`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    /// Whether a forced read is running.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reading: bool,
}

/// How far a usage reading can be trusted.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UsageKind {
    /// Read recently and the last read worked.
    Fresh,
    /// The last read failed or the reading is old: `why` says which. The reading is the last good one.
    Stale,
    /// There is no reading: `why` says why.
    Missing,
}

/// One account's Claude usage and where it came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageInfo {
    pub kind: UsageKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reading: Option<UsageReading>,
    /// Seconds since `reading.read_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_secs: Option<u64>,
    /// Why the reading is stale or missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// Where readings come from.
    pub source: String,
}

/// What a pane shows. Clients render a kind they do not know as an unsupported pane.
#[derive(Debug, Clone, PartialEq)]
pub enum PaneKind {
    /// Not chosen yet: the pane asks what it shows.
    Empty { extra: Extra },
    /// A shell. `cwd` is the directory it was last in and `agent` the coding agent it was running,
    /// both sampled by the daemon and saved so a restart opens the shell there and resumes the agent.
    /// `env` is the environment values picked for the shell (`pane_reload`'s `set`), set again
    /// after the person's startup files at every start. `command` is the line `pane_run` or a
    /// runner typed into the shell, kept while it runs so a restart types it again; the daemon
    /// drops it once the shell is back at its prompt. `command_root` says it was seen running as
    /// root, so a restart does not type it again unless a rule allows it. `program` is what holds the terminal's
    /// foreground, sampled with `cwd`; a client draws the pane's tile from it.
    Terminal {
        term: String,
        agent: Option<Box<TermAgent>>,
        env: std::collections::BTreeMap<String, String>,
        command: Option<String>,
        command_root: bool,
        program: Option<Box<TermProgram>>,
        /// Set when the pane's process is a command run with `pane_run`'s `exec`: it replaces the
        /// shell, and the record says how it ended.
        exec: Option<Box<TermExec>>,
        extra: Extra,
    },
    /// The artifact `artifact` names, served at `/artifacts/<pane>/` and reloaded when a file in
    /// its folder changes. The daemon resolves the folder from the scope and the name every time
    /// it needs one, so no path is held here and none crosses the API.
    Web { artifact: ArtifactRef, extra: Extra },
    /// An ordinary browser opened at `url`. Each client's browser is its own: wheeld is never told
    /// where either one navigates, so `url` is where a pane opens, not the page in view. Nothing about an
    /// artifact applies — no folder, no data directory, no token — because this is the open
    /// internet rather than something a project ships.
    Browser { url: String, extra: Extra },
    /// A pane of a plugin package (ADR-0041): the `[[pane]]` `pane` of the plugin `plugin`,
    /// whose Luau script each client runs and draws itself. wheeld sends the script's source
    /// (`plugin_source`), never what it draws. The plugin is found by id every time, in the
    /// space's project, then this machine, then the built-ins. `page` is
    /// set when the manifest names a web page for it (ADR-0080), as the path a client opens after
    /// `/artifacts/<pane>/`, percent-encoded; it then asks for no script. wheeld keeps it true to
    /// the manifest.
    Plugin { plugin: String, pane: String, page: Option<String>, extra: Extra },
    /// An agent, named `agent`, that the pane owns: it ends when the pane closes
    /// or changes kind. `agent` names the agent it runs (a key of the `agent.<name>.command`
    /// settings); `conversation` is that agent's own id for the conversation, saved once it is
    /// on disk so a restarted daemon can load it; the listing (`status`) carries the id the
    /// running agent is in even before then. `state` is the agent's state, filled in only in the
    /// layout listing (`status`): never saved, and never in the layout
    /// broadcast, where `agent_state_changed` carries it. `place` is the directory the agent runs
    /// in when it is not the space's, and the environment values picked for it.
    Agent {
        agent: String,
        harness: String,
        conversation: Option<String>,
        /// Every conversation the pane has shown, in the order it last showed each, oldest first;
        /// the last is `conversation`. wheeld appends one whenever the agent's conversation
        /// changes (a start, `agent_conversation_new`, `agent_conversation_resume`), moving an id
        /// it holds to the end, and saves it with the pane.
        visited: Vec<String>,
        state: Option<Box<AgentState>>,
        /// The model the pane's agent was started on, saved so a restart runs the agent on it
        /// again; the listing (`status`) replaces it with the model the running agent reports.
        model: Option<String>,
        /// The conversation's context use as last reported, saved with the layout so a restarted
        /// daemon shows it before the agent speaks again.
        context: Option<ContextUse>,
        /// The steps the agent lists for its work, saved for the same reason.
        steps: Vec<PlanItem>,
        place: Option<Box<AgentPlace>>,
        /// The permission mode and sandbox the agent was started with; in a layout listing
        /// (`status`) `permission_mode` is the mode the running agent is in now.
        permissions: Option<Box<AgentPermissions>>,
        /// The login the pane runs under; set by the listing (`status`), never saved.
        login: Option<Box<AgentLogin>>,
        extra: Extra,
    },
    /// Another pane's live content drawn in a second place (`pane_mirror`): `source` is that
    /// pane's id, the only thing a mirror holds. Each client draws the source's kind, attached to
    /// the source's terminal, agent or page, so typing or answering in a mirror acts on the
    /// source. `source` may be in any space of any session; wheeld closes a mirror when its source
    /// is gone.
    Mirror { source: String, extra: Extra },
    /// The files of `root`, a folder on wheeld's machine (ADR-0068): a tree of it beside a
    /// viewer, or, when `file` is set, that one file under `root` with no tree. Both are absolute
    /// and real (symlinks resolved); wheeld serves nothing outside `root`.
    Files {
        root: String,
        file: Option<String>,
        /// The pane may change its folder (`fs_set_root`). Without it the folder is fixed, as a
        /// one-file pane's file is.
        free: bool,
        extra: Extra,
    },
    /// Wheel's settings, drawn by each client from the settings ops; wheeld holds only that the
    /// pane shows them.
    Settings { extra: Extra },
    /// A kind this build does not know (saved by a newer one), kept whole so saving the
    /// layout writes it back unchanged.
    Unknown(UnknownPane),
}

impl PaneKind {
    /// A new empty pane.
    pub fn empty() -> Self {
        PaneKind::Empty {
            extra: Extra::default(),
        }
    }
}

/// The environment values picked for an agent pane's agent, saved flat in the pane as `env` (a
/// fork's home, the home a conversation switched over from a terminal ran in). A value the login
/// shell or the daemon gave is not saved: a restored pane asks the login shell again for every
/// variable it did not pick. An empty value picks no override: the agent runs with the
/// `agent.<name>.home` setting, else the daemon's own environment, and the shell is not asked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentPlace {
    pub env: std::collections::BTreeMap<String, String>,
}

impl AgentPlace {
    /// The place, or none when no value was picked.
    pub fn boxed(env: std::collections::BTreeMap<String, String>) -> Option<Box<AgentPlace>> {
        (!env.is_empty()).then(|| Box::new(AgentPlace { env }))
    }
}

/// Effective agent permissions, saved flat in the pane so restored processes keep the policy,
/// reviewer and selected sandbox or named profile independently. None inherits the harness config.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentPermissions {
    pub permission_mode: Option<String>,
    pub sandbox: Option<String>,
    pub approvals_reviewer: Option<String>,
    pub permission_profile: Option<String>,
}

impl AgentPermissions {
    /// The permissions, or none when every field inherits.
    pub fn boxed(
        permission_mode: Option<String>,
        sandbox: Option<String>,
        approvals_reviewer: Option<String>,
        permission_profile: Option<String>,
    ) -> Option<Box<AgentPermissions>> {
        (permission_mode.is_some() || sandbox.is_some() || approvals_reviewer.is_some() || permission_profile.is_some()).then(|| {
            Box::new(AgentPermissions {
                permission_mode,
                sandbox,
                approvals_reviewer,
                permission_profile,
            })
        })
    }
}

/// A coding agent running in a terminal pane: which one, the id of its agent, and the config
/// directory that agent lives under when that is not the agent's default one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermAgent {
    pub name: String,
    pub conversation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<String>,
    /// How full the agent's context window is, read by the daemon from the agent's own
    /// transcript; unset while it has no figure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextUse>,
}

/// How a terminal pane's process ended (ADR-0078).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TermEndHow {
    /// The process returned; `code` is its exit code.
    Exited,
    /// A signal ended it; `signal` names it.
    Signaled,
    /// wheeld restarted while it ran, and the pane's program is never started again, so no code
    /// exists.
    Lost,
}

/// How an `exec` pane's process ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermEnd {
    pub how: TermEndHow,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<String>,
}

/// A terminal pane whose process is the command `pane_run` was given with `exec`, not a shell.
/// Saved with the layout; a restart never runs the command again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermExec {
    pub command: String,
    /// None while the process runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<TermEnd>,
}

/// What `pane_exit` says about a pane's process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PaneExit {
    /// The pane's process runs (a wait that timed out says this too).
    Running,
    /// The process ended.
    Ended(TermEnd),
    /// No pane has this id any more.
    Gone,
}

/// The program holding a terminal's foreground, as names only: a client picks the pane's tile
/// from them. No argument text crosses the wire, so a secret on a command line stays in wheeld.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermProgram {
    /// The executable's file name.
    pub name: String,
    /// The executable's path, its last four components at most (`Delta.app/Contents/MacOS/delta`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// The first argument's file name, without a login shell's leading `-`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub argv0: String,
    /// The script a shell or an interpreter runs ([`runs_scripts`]): its first later argument
    /// that names an existing file, its last four path components at most. Any other program
    /// sends none, so the file a program opens stays in wheeld.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
}

/// Shells: at a prompt one is the terminal itself, and one running a file runs a script.
pub const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "ash", "ksh", "mksh", "csh", "tcsh", "nu", "nushell", "xonsh", "elvish", "yash", "pwsh", "powershell", "cmd",
];
/// Programs known by the script they run rather than by their own name; a version suffix
/// (`python3.12`) counts.
pub const INTERPRETERS: &[&str] = &["python", "node", "bun", "deno", "ruby", "php", "perl"];

/// Whether `name` (an executable's file name) is a shell or an interpreter, whose script names
/// what it runs.
pub fn runs_scripts(name: &str) -> bool {
    let name = name.trim_end_matches(".exe");
    SHELLS.contains(&name) || INTERPRETERS.iter().any(|i| name.strip_prefix(i).is_some_and(|v| v.is_empty() || v.starts_with(|c: char| c.is_ascii_digit())))
}

/// The fields of a known kind this build does not read (written by a newer one), kept so saving
/// the layout writes them back. Replacing the pane's kind drops them with the old content.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extra(serde_json::Map<String, serde_json::Value>);

/// A pane object this build cannot read: a `kind` it does not know, or a `web` pane whose artifact
/// it cannot make sense of (a scope from a newer build, a name no reference can hold). Only
/// deserializing makes one, and saving writes it back exactly as it arrived.
#[derive(Debug, Clone, PartialEq)]
pub struct UnknownPane(serde_json::Map<String, serde_json::Value>);

impl UnknownPane {
    /// The kind it was saved as.
    pub fn kind(&self) -> &str {
        self.0["kind"].as_str().unwrap_or_default()
    }
}

/// The kinds this build knows, as they appear on the wire.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
// Lives only while one pane (de)serializes, so its size costs nothing.
#[allow(clippy::large_enum_variant)]
enum KnownPaneKind {
    Empty,
    Terminal {
        term: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<Box<TermAgent>>,
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        env: std::collections::BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        command_root: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        program: Option<Box<TermProgram>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exec: Option<Box<TermExec>>,
    },
    Web {
        scope: ArtifactScope,
        name: String,
    },
    Browser {
        url: String,
    },
    Plugin {
        plugin: String,
        pane: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<String>,
    },
    Mirror {
        source: String,
    },
    Files {
        root: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        free: bool,
    },
    Settings,
    Agent {
        agent: String,
        /// A pane saved before panes named their agent ran Claude Code.
        #[serde(default = "default_harness")]
        harness: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        visited: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<AgentState>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<ContextUse>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        steps: Vec<PlanItem>,
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        env: std::collections::BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        permission_mode: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sandbox: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approvals_reviewer: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        permission_profile: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        login: Option<AgentLogin>,
    },
}

impl Serialize for PaneKind {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let (known, Extra(extra)) = match self {
            PaneKind::Empty { extra } => (KnownPaneKind::Empty, extra),
            PaneKind::Terminal {
                term,
                agent,
                env,
                command,
                command_root,
                program,
                exec,
                extra,
            } => (
                KnownPaneKind::Terminal {
                    term: term.clone(),
                    agent: agent.clone(),
                    env: env.clone(),
                    command: command.clone(),
                    command_root: *command_root,
                    program: program.clone(),
                    exec: exec.clone(),
                },
                extra,
            ),
            PaneKind::Web { artifact, extra } => (
                KnownPaneKind::Web {
                    scope: artifact.scope(),
                    name: artifact.name().to_string(),
                },
                extra,
            ),
            PaneKind::Browser { url, extra } => (
                KnownPaneKind::Browser { url: url.clone() },
                extra,
            ),
            PaneKind::Plugin {
                plugin,
                pane,
                page,
                extra,
            } => (
                KnownPaneKind::Plugin {
                    plugin: plugin.clone(),
                    pane: pane.clone(),
                    page: page.clone(),
                },
                extra,
            ),
            PaneKind::Mirror { source, extra } => (
                KnownPaneKind::Mirror {
                    source: source.clone(),
                },
                extra,
            ),
            PaneKind::Files { root, file, free, extra } => (
                KnownPaneKind::Files {
                    root: root.clone(),
                    file: file.clone(),
                    free: *free,
                },
                extra,
            ),
            PaneKind::Agent {
                agent,
                harness,
                conversation,
                visited,
                state,
                model,
                context,
                steps,
                place,
                permissions,
                login,
                extra,
            } => (
                KnownPaneKind::Agent {
                    agent: agent.clone(),
                    harness: harness.clone(),
                    conversation: conversation.clone(),
                    visited: visited.clone(),
                    state: state.as_deref().cloned(),
                    model: model.clone(),
                    context: *context,
                    steps: steps.clone(),
                    env: place.as_ref().map(|p| p.env.clone()).unwrap_or_default(),
                    permission_mode: permissions.as_ref().and_then(|p| p.permission_mode.clone()),
                    sandbox: permissions.as_ref().and_then(|p| p.sandbox.clone()),
                    approvals_reviewer: permissions.as_ref().and_then(|p| p.approvals_reviewer.clone()),
                    permission_profile: permissions.as_ref().and_then(|p| p.permission_profile.clone()),
                    login: login.as_deref().cloned(),
                },
                extra,
            ),
            PaneKind::Settings { extra } => (KnownPaneKind::Settings, extra),
            PaneKind::Unknown(UnknownPane(raw)) => return raw.serialize(serializer),
        };
        let mut fields = known_fields(&known).map_err(serde::ser::Error::custom)?;
        fields.extend(extra.clone());
        fields.serialize(serializer)
    }
}

/// A known kind's own wire fields, `kind` included.
fn known_fields(
    known: &KnownPaneKind,
) -> Result<serde_json::Map<String, serde_json::Value>, serde_json::Error> {
    match serde_json::to_value(known)? {
        serde_json::Value::Object(fields) => Ok(fields),
        other => Err(serde::ser::Error::custom(format!(
            "pane kind serialized as {other}, not an object"
        ))),
    }
}

impl<'de> Deserialize<'de> for PaneKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
        match raw.get("kind").and_then(|k| k.as_str()) {
            Some("empty" | "terminal" | "web" | "browser" | "plugin" | "mirror" | "files" | "settings" | "agent") => {}
            Some(_) => return Ok(PaneKind::Unknown(UnknownPane(raw))),
            None => return Err(serde::de::Error::custom("pane has no string `kind`")),
        }
        let known: KnownPaneKind =
            match serde_json::from_value(serde_json::Value::Object(raw.clone())) {
                Ok(known) => known,
                // A web pane whose `scope` this build does not know was written by a newer one, and
                // a browser pane with no `url` or a `url` that is not a string is a layout nothing
                // wrote — a hand edit, or a torn file. Keep the pane whole, like any unknown kind,
                // rather than failing the whole layout: one pane nobody here can draw must never
                // cost every space in the file.
                Err(_) if raw["kind"] == "web" || raw["kind"] == "browser" || raw["kind"] == "plugin" || raw["kind"] == "files" => {
                    return Ok(PaneKind::Unknown(UnknownPane(raw)))
                }
                Err(e) => return Err(serde::de::Error::custom(e)),
            };
        let fields = known_fields(&known).map_err(serde::de::Error::custom)?;
        let extra = Extra(
            raw.iter()
                .filter(|(key, _)| !fields.contains_key(*key))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        );
        Ok(match known {
            KnownPaneKind::Empty => PaneKind::Empty { extra },
            KnownPaneKind::Terminal {
                term,
                agent,
                env,
                command,
                command_root,
                program,
                exec,
            } => PaneKind::Terminal {
                term,
                agent,
                env,
                command,
                command_root,
                program,
                exec,
                extra,
            },
            // The same for a name no reference can hold, which only a hand-edited layout has.
            KnownPaneKind::Web { scope, name } => match ArtifactRef::new(scope, &name) {
                Ok(artifact) => PaneKind::Web { artifact, extra },
                Err(_) => PaneKind::Unknown(UnknownPane(raw)),
            },
            // A page this build would refuse to open is not a browser pane it can draw: a layout
            // only reaches here by hand or by damage, and the rule about what a pane may point at
            // holds against the file as well as against a caller.
            KnownPaneKind::Browser { url } => match page_allowed(&url) {
                true => PaneKind::Browser { url, extra },
                false => PaneKind::Unknown(UnknownPane(raw)),
            },
            KnownPaneKind::Plugin { plugin, pane, page } => PaneKind::Plugin {
                plugin,
                pane,
                page,
                extra,
            },
            KnownPaneKind::Mirror { source } => PaneKind::Mirror { source, extra },
            KnownPaneKind::Settings => PaneKind::Settings { extra },
            KnownPaneKind::Files { root, file, free } => PaneKind::Files { root, file, free, extra },
            KnownPaneKind::Agent {
                agent,
                harness,
                conversation,
                visited,
                state,
                model,
                context,
                steps,
                env,
                permission_mode,
                sandbox,
                approvals_reviewer,
                permission_profile,
                login,
            } => PaneKind::Agent {
                agent,
                harness,
                conversation,
                visited,
                state: state.map(Box::new),
                model,
                context,
                steps,
                place: AgentPlace::boxed(env),
                permissions: AgentPermissions::boxed(
                    permission_mode,
                    sandbox,
                    approvals_reviewer,
                    permission_profile,
                ),
                login: login.map(Box::new),
                extra,
            },
        })
    }
}

/// What `pane_set_kind` turns a pane into.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NewPaneKind {
    Empty,
    Terminal,
    /// A web view of an artifact; needs `artifact`, and takes an optional `scope`.
    Web,
    /// An ordinary browser; takes an optional `url`, and opens the `browser.homepage` setting
    /// without one.
    Browser,
    /// A plugin's pane; needs `plugin`, a plugin id and a pane id.
    Plugin,
    /// A Files pane; needs `files`, the folder or the one file it shows.
    Files,
    /// Wheel's settings.
    Settings,
}

/// The two ways a pane shows a Claude Code conversation: wheel's agent chat, or the Claude Code
/// TUI in a terminal.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PaneView {
    Agent,
    Terminal,
}

/// What `pane_start` puts in a pane.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StartKind {
    /// A shell in the space's directory.
    Terminal,
    /// An agent running the daemon's agent command in the space's directory.
    Agent,
}

/// Parse a unit enum from its wire name, e.g. `"right"` as [`Dir::Right`].
pub fn from_wire<T: serde::de::DeserializeOwned>(name: &str) -> Result<T, String> {
    serde_json::from_value(serde_json::Value::String(name.to_string()))
        .map_err(|_| format!("{name:?} is not one of the accepted values"))
}

/// The turns of `user` and `reload` events still waiting to start: no `turn_start` for them yet.
/// The one rule text transcripts use to mark a message `(queued)`.
pub fn queued_turns(events: &[StampedEvent]) -> std::collections::HashSet<u64> {
    let mut queued = std::collections::HashSet::new();
    for e in events {
        match e.event {
            AgentEvent::User { turn, .. } | AgentEvent::Reload { turn, .. } => {
                queued.insert(turn);
            }
            AgentEvent::TurnStart { turn } => {
                queued.remove(&turn);
            }
            _ => {}
        }
    }
    queued
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_term_stream_names_its_terminal_and_the_position_it_resumes_from() {
        assert_eq!(term_stream_target("t1", None, false), "/term/t1");
        let at = TermPosition { epoch: "9f00".into(), offset: 1234 };
        assert_eq!(term_stream_target("t1", Some(&at), true), "/term/t1?from=9f00.1234&whole_lines=1");
        assert_eq!(TermPosition::parse("9f00.1234"), Some(at));
        for bad in ["", "9f00", ".12", "zz.1", "9f00.x", "9f00.-1"] {
            assert_eq!(TermPosition::parse(bad), None, "{bad}");
        }
        let attached = TermStreamMsg::Attached { replay_bytes: 5, resumed: true, at: TermPosition { epoch: "a".into(), offset: 7 }, cols: 80, rows: 24 };
        let text = serde_json::to_string(&attached).unwrap();
        assert_eq!(text, r#"{"type":"attached","replay_bytes":5,"resumed":true,"at":{"epoch":"a","offset":7},"cols":80,"rows":24}"#);
        assert_eq!(serde_json::from_str::<TermStreamMsg>(&text).unwrap(), attached);
        assert_eq!(serde_json::to_string(&TermStreamMsg::Exited { code: Some(3) }).unwrap(), r#"{"type":"exited","code":3}"#);
        assert_eq!(sibling_socket("ws://127.0.0.1:7420/ws?token=abc", "/term/t1").as_deref(), Some("ws://127.0.0.1:7420/term/t1?token=abc"));
        assert_eq!(sibling_socket("wss://h.ts.net/ws?token=abc", "/term/t1?whole_lines=1").as_deref(), Some("wss://h.ts.net/term/t1?whole_lines=1&token=abc"));
        assert_eq!(sibling_socket("ws://h:1/ws", "/term/t1").as_deref(), Some("ws://h:1/term/t1"));
        assert_eq!(sibling_socket("nonsense", "/term/t1"), None);
    }
    #[test]
    fn a_view_address_names_its_space_plugin_and_view_and_nothing_else_parses() {
        let address = super::view_address("s1", "board", "main");
        assert_eq!(address, "view:s1/board/main");
        assert_eq!(super::parse_view_address(&address), Some(("s1", "board", "main")));
        for other in ["p12", "view:s1/board", "view:s1/board/main/x", "view:/board/main", "view:s1//main", "views:s1/b/m"] {
            assert_eq!(super::parse_view_address(other), None, "{other}");
        }
    }

    #[test]
    fn a_row_address_names_its_space_plugin_and_pane_and_nothing_else_parses() {
        let address = super::row_address("s1", "usage", "strip");
        assert_eq!(address, "row:s1/usage/strip");
        assert_eq!(super::parse_row_address(&address), Some(("s1", "usage", "strip")));
        for other in ["p12", "row:s1/usage", "row:s1/usage/strip/x", "row:/usage/strip", "row:s1//strip", "view:s1/usage/strip"] {
            assert_eq!(super::parse_row_address(other), None, "{other}");
        }
    }

    #[test]
    fn a_footer_address_names_its_agent_pane_plugin_and_entry_and_nothing_else_parses() {
        let address = super::footer_address("p12", "agent", "footer");
        assert_eq!(address, "footer:p12/agent/footer");
        assert_eq!(super::parse_footer_address(&address), Some(("p12", "agent", "footer")));
        for other in ["p12", "footer:p12/agent", "footer:p12/agent/footer/x", "footer:/agent/footer", "row:s1/usage/strip"] {
            assert_eq!(super::parse_footer_address(other), None, "{other}");
        }
    }

    #[test]
    fn a_plugin_address_names_its_plugin_and_pane_and_nothing_else_parses() {
        let address = super::plugin_address("feed", "feed");
        assert_eq!(address, "plugin:feed/feed");
        assert_eq!(super::parse_plugin_address(&address), Some(("feed", "feed")));
        for other in ["p12", "plugin:feed", "plugin:/feed", "plugin:feed/", "plugin:feed/a/b", "view:s1/feed/feed"] {
            assert_eq!(super::parse_plugin_address(other), None, "{other}");
        }
    }

    #[test]
    fn an_instance_directory_is_librarys_on_macos_and_xdgs_elsewhere() {
        use std::path::{Path, PathBuf};
        let home = Path::new("/h");
        let pick = |macos, xdg: Option<&str>| {
            super::pick_base(macos, home, "Library/Logs", xdg.map(Into::into), ".local/state")
        };
        assert_eq!(pick(true, Some("/x")), PathBuf::from("/h/Library/Logs"));
        assert_eq!(pick(false, Some("/x")), PathBuf::from("/x"));
        assert_eq!(pick(false, Some("rel")), PathBuf::from("/h/.local/state"));
        assert_eq!(pick(false, None), PathBuf::from("/h/.local/state"));
    }

    #[test]
    fn a_pane_frame_reads_four_numbers_with_a_size_above_zero() {
        assert_eq!(super::PaneFrame::parse("40, 40,600,400"), Some(super::PaneFrame { x: 40., y: 40., w: 600., h: 400. }));
        for bad in ["40,40,600", "40,40,0,400", "a,b,c,d", "1,2,3,4,5", "1,2,inf,4"] {
            assert_eq!(super::PaneFrame::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_plugin_pane_round_trips_and_a_torn_one_is_kept_whole() {
        use super::*;
        let wire = r#"{"kind":"plugin","plugin":"sample","pane":"counter"}"#;
        let kind: PaneKind = serde_json::from_str(wire).unwrap();
        assert!(matches!(&kind, PaneKind::Plugin { plugin, pane, .. } if plugin == "sample" && pane == "counter"));
        assert_eq!(serde_json::to_value(&kind).unwrap(), serde_json::from_str::<serde_json::Value>(wire).unwrap());
        let page = r#"{"kind":"plugin","plugin":"sample","pane":"counter","page":"web/a.html"}"#;
        let kind: PaneKind = serde_json::from_str(page).unwrap();
        assert!(matches!(&kind, PaneKind::Plugin { page: Some(page), .. } if page == "web/a.html"));
        assert_eq!(serde_json::to_value(&kind).unwrap(), serde_json::from_str::<serde_json::Value>(page).unwrap());
        let torn: PaneKind = serde_json::from_str(r#"{"kind":"plugin","plugin":"sample"}"#).unwrap();
        assert!(matches!(torn, PaneKind::Unknown(_)));
    }

    #[test]
    fn a_notify_and_its_toast_carry_the_level_text_and_pane_by_name() {
        use super::*;
        let sent = ClientMsg::Notify {
            req: Some(3),
            id: "n1".into(),
            level: NoticeLevel::Warning,
            text: "disk low".into(),
            pane: None,
            buttons: vec![],
        };
        assert_eq!(
            serde_json::to_string(&sent).unwrap(),
            r#"{"op":"notify","req":3,"id":"n1","level":"warning","text":"disk low"}"#
        );
        let heard: ServerMsg =
            serde_json::from_str(r#"{"ev":"toast","id":"n1","level":"error","text":"x","pane":"p4"}"#).unwrap();
        assert_eq!(
            heard,
            ServerMsg::Toast {
                id: "n1".into(),
                level: NoticeLevel::Error,
                text: "x".into(),
                pane: Some("p4".into()),
                buttons: vec![],
            }
        );
    }

    #[test]
    fn a_next_turn_option_says_so_on_the_wire_and_any_other_says_nothing() {
        let option = |next_turn| ConfigOption {
            id: "mode".into(),
            name: "Approvals".into(),
            description: None,
            category: Some("mode".into()),
            next_turn,
            kind: ConfigKind::Boolean { current: true },
        };
        assert!(serde_json::to_string(&option(true)).unwrap().contains(r#""next_turn":true"#));
        let plain = serde_json::to_string(&option(false)).unwrap();
        assert!(!plain.contains("next_turn"), "{plain}");
        let read: ConfigOption = serde_json::from_str(&plain).unwrap();
        assert!(!read.next_turn);
    }

    #[test]
    fn a_status_from_a_server_that_predates_the_protocol_version_reads_as_version_1() {
        use super::*;
        let old = r#"{"ev":"status","version":"0.1.0","uptime_secs":5,"log_path":"","terms":[],"perms":[],"spaces":[]}"#;
        let ServerMsg::Status { protocol, .. } = serde_json::from_str(old).unwrap() else {
            panic!("not a status")
        };
        assert_eq!(protocol, 1);
        let new = old.replace(
            r#""uptime_secs""#,
            &format!(r#""protocol":{PROTOCOL_VERSION},"uptime_secs""#),
        );
        let ServerMsg::Status { protocol, .. } = serde_json::from_str(&new).unwrap() else {
            panic!("not a status")
        };
        assert_eq!(protocol, PROTOCOL_VERSION);
    }

    #[test]
    fn a_space_takes_the_highest_status_and_adds_up_what_waits() {
        use PaneStatus::*;
        let status = PaneStatus::of_space([
            Working { progress: None, note: None, phase: None },
            NeedsYou {
                waiting: 2,
                reason: None,
            },
            Working { progress: None, note: None, phase: None },
            Idle,
            NeedsYou {
                waiting: 1,
                reason: Some("Bash: make".into()),
            },
            Working { progress: None, note: None, phase: None },
        ]);
        assert_eq!(
            status,
            Some(NeedsYou {
                waiting: 3,
                reason: Some("Bash: make".into())
            })
        );
        assert_eq!(
            PaneStatus::of_space([Idle, Working { progress: None, note: None, phase: None }, Stopped { reason: Some("exit 1".into()) }, Stopped { reason: None }]),
            Some(Stopped { reason: Some("exit 1".into()) })
        );
        assert_eq!(
            serde_json::to_value(Stopped { reason: Some("exit 1".into()) }).unwrap(),
            serde_json::json!({"kind": "stopped", "reason": "exit 1"})
        );
        assert_eq!(serde_json::to_value(Stopped { reason: None }).unwrap(), serde_json::json!({"kind": "stopped"}));
        // A client built before `reason` reads the same object as its plain `stopped`.
        #[derive(serde::Deserialize, Debug, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum Before {
            Stopped,
            Working,
        }
        assert_eq!(serde_json::from_value::<Before>(serde_json::json!({"kind": "stopped", "reason": "exit 1"})).unwrap(), Before::Stopped);
        // And one built before `progress` reads a working pane with progress as plain `working`.
        assert_eq!(serde_json::from_value::<Before>(serde_json::json!({"kind": "working", "progress": 40})).unwrap(), Before::Working);
        assert_eq!(serde_json::to_value(Working { progress: None, note: None, phase: None }).unwrap(), serde_json::json!({"kind": "working"}));
        assert_eq!(
            PaneStatus::of_space([Working { progress: Some(40), note: None, phase: None }, Working { progress: Some(90), note: None, phase: None }]),
            Some(Working { progress: Some(40), note: None, phase: None })
        );
        assert_eq!(PaneStatus::of_space([Idle, Working { progress: None, note: None, phase: None }]), Some(Working { progress: None, note: None, phase: None }));
        assert_eq!(PaneStatus::of_space([]), None);
        assert_eq!(
            serde_json::to_value(NeedsYou {
                waiting: 1,
                reason: None
            })
            .unwrap(),
            serde_json::json!({"kind": "needs_you", "waiting": 1})
        );
        assert_eq!(
            serde_json::to_value(NeedsYou {
                waiting: 1,
                reason: Some("Bash: make".into())
            })
            .unwrap(),
            serde_json::json!({"kind": "needs_you", "waiting": 1, "reason": "Bash: make"})
        );
    }

    #[test]
    fn a_user_message_is_queued_until_its_turn_starts() {
        let ev = |e| StampedEvent::unstamped(e);
        let events = vec![
            ev(AgentEvent::User {
                turn: 1,
                text: "a".into(),
            }),
            ev(AgentEvent::TurnStart { turn: 1 }),
            ev(AgentEvent::User {
                turn: 2,
                text: "b".into(),
            }),
        ];
        assert_eq!(queued_turns(&events), [2].into_iter().collect());
    }

    #[test]
    fn typed_text_names_a_web_address_a_file_or_nothing() {
        for (typed, page) in [
            ("example.com", "https://example.com"),
            ("  localhost:3000/x ", "https://localhost:3000/x"),
            ("127.0.0.1:8000", "https://127.0.0.1:8000"),
            (
                "http://example.com/a b?q=c\td",
                "http://example.com/a%20b?q=c%09d",
            ),
            ("/tmp/a b#1.html", "file:///tmp/a%20b%231.html"),
            ("~/notes.html", "file:///Users/me/notes.html"),
            ("file://localhost/tmp/a.html", "file://localhost/tmp/a.html"),
            ("ABOUT:BLANK", "ABOUT:BLANK"),
        ] {
            assert_eq!(
                page_typed(typed, "/Users/me").as_deref(),
                Ok(page),
                "{typed:?}"
            );
        }
        for refused in [
            "",
            "rust async",
            "https://exa mple.com",
            "http://",
            "http://:80/",
            "mailto:a@b.com",
            "ftp://example.com",
            "data:text/html,hi",
            "javascript:alert(1)",
            "blob:https://x/y",
            "file:/tmp/a.html",
            "file://otherhost/x",
            "~bob/x",
            "/",
        ] {
            assert!(
                page_typed(refused, "/Users/me").is_err(),
                "{refused:?} is no page"
            );
        }
    }

    #[test]
    fn an_artifact_name_is_one_plain_component() {
        for good in ["beads", "status-dash", "a", "epg_2", "Mixed.Case"] {
            let r = ArtifactRef::new(ArtifactScope::Machine, good).unwrap();
            assert_eq!((r.scope(), r.name()), (ArtifactScope::Machine, good));
        }
        for bad in [
            "",
            ".",
            "..",
            "/",
            "/etc",
            "a/b",
            "a/",
            "../out",
            ".env",
            "-x",
            "sub/../..",
        ] {
            assert!(
                ArtifactRef::new(ArtifactScope::Project, bad).is_err(),
                "{bad:?} is not an artifact name"
            );
        }
    }

    #[test]
    fn client_messages_use_snake_case_op_tags() {
        let msg = ClientMsg::TermOpen {
            req: Some(3),
            cwd: None,
            cols: 80,
            rows: 24,
        };
        let json = serde_json::to_string(&msg).unwrap();
        assert_eq!(json, r#"{"op":"term_open","req":3,"cols":80,"rows":24}"#);
        assert_eq!(serde_json::from_str::<ClientMsg>(&json).unwrap(), msg);
    }

    #[test]
    fn tool_content_is_tagged_by_type() {
        let update = AgentEvent::ToolUpdate {
            id: "c1".into(),
            title: None,
            status: None,
            content: Some(vec![ToolContent::Diff {
                path: "a.rs".into(),
                old_text: None,
                new_text: "x".into(),
            }]),
            exit_code: None,
        };
        let json = serde_json::to_string(&update).unwrap();
        assert_eq!(
            json,
            r#"{"kind":"tool_update","id":"c1","content":[{"type":"diff","path":"a.rs","new_text":"x"}]}"#
        );
        assert_eq!(serde_json::from_str::<AgentEvent>(&json).unwrap(), update);
        // A call with no content leaves the field off.
        let call: AgentEvent = serde_json::from_str(
            r#"{"kind":"tool_call","id":"c1","title":"ls","tool_kind":"execute","status":"pending"}"#,
        )
        .unwrap();
        assert!(matches!(call, AgentEvent::ToolCall { content, .. } if content.is_empty()));
        let newer: ToolContent = serde_json::from_str(r#"{"type":"hologram","depth":3}"#).unwrap();
        assert_eq!(newer, ToolContent::Unknown);
    }

    #[test]
    fn an_event_kind_or_phase_this_build_does_not_know_is_kept_whole() {
        let newer: StampedEvent =
            serde_json::from_str(r#"{"kind":"hologram","at":9,"frames":[1,2]}"#).unwrap();
        assert_eq!(newer.at, Some(9));
        assert!(matches!(&newer.event, AgentEvent::Unknown(raw) if raw.tag("kind") == "hologram"));
        assert_eq!(
            serde_json::to_value(&newer).unwrap(),
            serde_json::json!({"kind":"hologram","at":9,"frames":[1,2]})
        );
        let state: AgentState = serde_json::from_str(r#"{"phase":"dreaming","depth":2}"#).unwrap();
        assert_eq!(state.phase(), "dreaming");
        assert_eq!(
            serde_json::to_value(&state).unwrap(),
            serde_json::json!({"phase":"dreaming","depth":2})
        );
        // A kind this build knows with a field missing is still an error, as in WheelKit.
        assert!(serde_json::from_str::<AgentEvent>(r#"{"kind":"text"}"#).is_err());
        assert!(serde_json::from_str::<AgentState>(r#"{"phase":"busy"}"#).is_err());
        assert!(serde_json::from_str::<AgentEvent>(r#"{"text":"no kind"}"#).is_err());
    }

    #[test]
    fn every_known_event_kind_and_phase_is_read_as_itself() {
        // A variant added to either enum fails to compile here until it has a fixture, and each
        // fixture's tag must be in its list.
        let events = [
            AgentEvent::User { turn: 1, text: "a".into() },
            AgentEvent::TurnStart { turn: 1 },
            AgentEvent::Text { text: "a".into() },
            AgentEvent::Thought { text: "a".into() },
            AgentEvent::TextRevised { streamed: "a".into(), text: "b".into() },
            AgentEvent::ThoughtRevised { streamed: "a".into(), text: "b".into() },
            AgentEvent::ToolCall {
                id: "c".into(),
                title: "t".into(),
                tool_kind: "read".into(),
                status: "pending".into(),
                content: vec![],
                detail: None,
            },
            AgentEvent::ToolUpdate { id: "c".into(), title: None, status: None, content: None, exit_code: Some(2) },
            AgentEvent::Plan { entries: vec![] },
            AgentEvent::Mode { mode: "plan".into() },
            AgentEvent::TurnEnd { turn: 1, stop_reason: "end_turn".into() },
            AgentEvent::Retract { turn: 1 },
            AgentEvent::Reload { turn: 2, text: "Reload".into() },
            AgentEvent::Card { card: CardRef::Pane { pane: "p1".into() } },
            AgentEvent::Error { turn: None, message: "x".into() },
        ];
        for event in &events {
            match event {
                AgentEvent::User { .. }
                | AgentEvent::TurnStart { .. }
                | AgentEvent::Text { .. }
                | AgentEvent::Thought { .. }
                | AgentEvent::TextRevised { .. }
                | AgentEvent::ThoughtRevised { .. }
                | AgentEvent::ToolCall { .. }
                | AgentEvent::ToolUpdate { .. }
                | AgentEvent::Plan { .. }
                | AgentEvent::Mode { .. }
                | AgentEvent::TurnEnd { .. }
                | AgentEvent::Retract { .. }
                | AgentEvent::Reload { .. }
                | AgentEvent::Card { .. }
                | AgentEvent::Error { .. } => {}
                AgentEvent::Unknown(_) => unreachable!(),
            }
            let json = serde_json::to_value(event).unwrap();
            assert!(AGENT_EVENT_KINDS.contains(&json["kind"].as_str().unwrap()), "{json}");
            assert_eq!(&serde_json::from_value::<AgentEvent>(json.clone()).unwrap(), event, "{json}");
        }
        assert_eq!(events.len(), AGENT_EVENT_KINDS.len());
        let states = [
            AgentState::Starting,
            AgentState::Ready,
            AgentState::Busy { queued: 1 },
            AgentState::Failed { message: "x".into() },
            AgentState::Switching,
            AgentState::GaveUp { tries: 3, message: "x".into() },
        ];
        for state in &states {
            match state {
                AgentState::Starting
                | AgentState::Ready
                | AgentState::Busy { .. }
                | AgentState::Failed { .. }
                | AgentState::Switching
                | AgentState::GaveUp { .. } => {}
                AgentState::Unknown(_) => unreachable!(),
            }
            let json = serde_json::to_value(state).unwrap();
            assert_eq!(json["phase"].as_str(), Some(state.phase()), "{json}");
            assert!(AGENT_PHASES.contains(&state.phase()), "{json}");
            assert_eq!(&serde_json::from_value::<AgentState>(json.clone()).unwrap(), state, "{json}");
        }
        assert_eq!(states.len(), AGENT_PHASES.len());
    }

    #[test]
    fn a_stamp_sits_beside_the_event_fields() {
        let stamped = StampedEvent {
            at: Some(1_760_000_000_000),
            event: AgentEvent::TurnStart { turn: 2 },
        };
        let json = serde_json::to_string(&stamped).unwrap();
        assert_eq!(json, r#"{"at":1760000000000,"kind":"turn_start","turn":2}"#);
        assert_eq!(
            serde_json::from_str::<StampedEvent>(&json).unwrap(),
            stamped
        );
        let replayed = StampedEvent::unstamped(AgentEvent::Text { text: "hi".into() });
        assert_eq!(
            serde_json::to_string(&replayed).unwrap(),
            r#"{"kind":"text","text":"hi"}"#
        );
    }

    #[test]
    fn a_pane_kind_this_build_lacks_round_trips_unchanged() {
        let saved = serde_json::json!({"node": "pane", "id": "p9", "kind": "hologram", "depth": 3});
        let node: Node = serde_json::from_value(saved.clone()).unwrap();
        assert!(matches!(
            &node,
            Node::Pane { kind: PaneKind::Unknown(pane), .. } if pane.kind() == "hologram"
        ));
        assert_eq!(serde_json::to_value(&node).unwrap(), saved);

        let terminal =
            serde_json::json!({"node": "pane", "id": "p2", "kind": "terminal", "term": "t3"});
        let node: Node = serde_json::from_value(terminal.clone()).unwrap();
        assert!(
            matches!(&node, Node::Pane { kind: PaneKind::Terminal { term, .. }, .. } if term == "t3")
        );
        assert_eq!(serde_json::to_value(&node).unwrap(), terminal);

        // A pane's name never takes a web pane's artifact name, which is `name` on the wire.
        let named: Node = serde_json::from_value(
            serde_json::json!({"node": "pane", "id": "p5", "kind": "web", "scope": "project", "name": "viewer", "pane_name": "Docs"}),
        )
        .unwrap();
        assert!(
            matches!(&named, Node::Pane { name: Some(n), kind: PaneKind::Web { artifact, .. }, .. } if n == "Docs" && artifact.name() == "viewer"),
            "{named:?}"
        );
        assert_eq!(serde_json::to_value(&named).unwrap()["pane_name"], "Docs");
        // A known kind keeps the fields a newer build added to it.
        let newer = serde_json::json!(
            {"node": "pane", "id": "p2", "kind": "terminal", "term": "t3", "extra": 1}
        );
        let node: Node = serde_json::from_value(newer.clone()).unwrap();
        assert_eq!(serde_json::to_value(&node).unwrap(), newer);
        let web = serde_json::json!(
            {"node": "pane", "id": "p5", "kind": "web", "scope": "project", "name": "viewer"}
        );
        let node: Node = serde_json::from_value(web.clone()).unwrap();
        assert!(matches!(
            &node,
            Node::Pane { kind: PaneKind::Web { artifact, .. }, .. }
                if artifact.scope() == ArtifactScope::Project && artifact.name() == "viewer"
        ));
        assert_eq!(serde_json::to_value(&node).unwrap(), web);
        // A saved layout a person edited by hand cannot smuggle a path in as a name, and a scope a
        // newer build wrote is not one either. Both keep the pane as an unknown one and write it
        // back unchanged, rather than failing the layout and taking every space with it.
        let mut unreadable: Vec<serde_json::Value> =
            ["/etc", "../out", ".", "..", ".env", "a/b", ""]
                .iter()
                .map(|bad| {
                    serde_json::json!(
                        {"node": "pane", "id": "p5", "kind": "web", "scope": "project", "name": bad}
                    )
                })
                .collect();
        unreadable.push(serde_json::json!(
            {"node": "pane", "id": "p5", "kind": "web", "scope": "hologram", "name": "viewer"}
        ));
        unreadable.push(serde_json::json!({"node": "pane", "id": "p5", "kind": "web"}));
        for saved in unreadable {
            let node: Node = serde_json::from_value(saved.clone())
                .unwrap_or_else(|e| panic!("{saved} failed the layout: {e}"));
            assert!(
                matches!(&node, Node::Pane { kind: PaneKind::Unknown(pane), .. } if pane.kind() == "web"),
                "{saved} is not a web pane this build can read"
            );
            assert_eq!(serde_json::to_value(&node).unwrap(), saved);
        }
        let agent = serde_json::json!({"node": "pane", "id": "p6", "kind": "agent", "agent": "w7", "harness": "codex"});
        let node: Node = serde_json::from_value(agent.clone()).unwrap();
        assert!(
            matches!(&node, Node::Pane { kind: PaneKind::Agent { agent, harness, .. }, .. } if agent == "w7" && harness == "codex")
        );
        assert_eq!(serde_json::to_value(&node).unwrap(), agent);
        // The listing's login rides on the agent pane and comes back whole; a pane without one
        // (every saved layout) reads as none.
        let listed = serde_json::json!({"node": "pane", "id": "p6", "kind": "agent", "agent": "w7", "harness": "claude",
            "login": {"home": "/h/.claude-work", "billing": "Max 20x", "email": "pat@work.example"}});
        let node: Node = serde_json::from_value(listed.clone()).unwrap();
        assert!(matches!(&node, Node::Pane { kind: PaneKind::Agent { login: Some(l), .. }, .. }
            if l.home == "/h/.claude-work" && l.email.as_deref() == Some("pat@work.example")));
        assert_eq!(serde_json::to_value(&node).unwrap(), listed);
        // Picked environment values ride on the agent pane as `env` and come back whole.
        let picked = serde_json::json!({"node": "pane", "id": "p6", "kind": "agent", "agent": "w7", "harness": "claude",
            "env": {"CLAUDE_CONFIG_DIR": "/h/.claude-work"}});
        let node: Node = serde_json::from_value(picked.clone()).unwrap();
        assert!(
            matches!(&node, Node::Pane { kind: PaneKind::Agent { place: Some(p), .. }, .. }
            if p.env.get("CLAUDE_CONFIG_DIR").map(String::as_str) == Some("/h/.claude-work"))
        );
        assert_eq!(serde_json::to_value(&node).unwrap(), picked);
        // A pane saved without an agent name ran Claude Code.
        let old = serde_json::json!({"node": "pane", "id": "p6", "kind": "agent", "agent": "w7"});
        let node: Node = serde_json::from_value(old).unwrap();
        assert!(
            matches!(&node, Node::Pane { kind: PaneKind::Agent { harness, login: None, .. }, .. } if harness == "claude")
        );
        let saved = serde_json::json!({"node": "pane", "id": "p6", "kind": "agent", "agent": "w7", "harness": "claude", "conversation": "abc"});
        let node: Node = serde_json::from_value(saved.clone()).unwrap();
        assert!(
            matches!(&node, Node::Pane { kind: PaneKind::Agent { conversation: Some(id), extra, .. }, .. } if id == "abc" && *extra == Extra::default())
        );
        assert_eq!(serde_json::to_value(&node).unwrap(), saved);
        let empty = serde_json::json!({"node": "pane", "id": "p4", "kind": "empty", "hint": "x"});
        let node: Node = serde_json::from_value(empty.clone()).unwrap();
        assert_eq!(serde_json::to_value(&node).unwrap(), empty);
        // A pane with no kind, or a known kind that is malformed, is still an error.
        assert!(
            serde_json::from_value::<Node>(serde_json::json!({"node": "pane", "id": "p2"}))
                .is_err()
        );
        assert!(serde_json::from_value::<Node>(
            serde_json::json!({"node": "pane", "id": "p2", "kind": 7})
        )
        .is_err());
        assert!(serde_json::from_value::<Node>(
            serde_json::json!({"node": "pane", "id": "p2", "kind": "terminal"})
        )
        .is_err());
    }
}
// perf 1793567529
// perf 1793570682

