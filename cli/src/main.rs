//! `wheel`: drive a running `wheeld` from the command line. Every command speaks the same
//! WebSocket protocol the apps use, so anything a client can do, a script can check.
//!
//! Exit codes: 0 success, 2 bad arguments, 3 timed out before `--until` matched,
//! 4 the terminal exited before `--until` matched, 5 could not connect or authenticate,
//! 6 the daemon refused the request, 7 lost the connection after connecting (the request may
//! already have taken effect), 1 anything else.

mod hook;
mod servers;
mod ssh;
mod statusline;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;
use wheel_proto::hosts::query_value as escape;
use wheel_proto::{
    StepsChange,
    PresetAction, PresetArea,
    ArtifactScope, ClientMsg, ConfigKind, Dir, DirEntry, NewPaneKind,
    PaneView, ServerMsg, AgentEvent, AgentState, SettingInfo, SettingOrigin, StartKind,
    TimerState, ToolContent,
};

#[derive(Parser)]
#[command(
    name = "wheel",
    about = "Drive a running wheeld",
    after_help = "AI agents: run `wheel --skill` for the guide to every command. Inside a Wheel pane, \
WHEEL_URL, WHEEL_TOKEN_FILE and WHEEL_PANE are already set."
)]
struct Cli {
    /// Daemon WebSocket URL.
    #[arg(long, global = true, env = "WHEEL_URL", default_value_t = format!("ws://{}/ws", wheel_proto::DEFAULT_LISTEN))]
    url: String,
    /// File holding the daemon's client token. Defaults to ~/Library/Application Support/wheel/token
    /// (~/.local/share/wheel/token on Linux).
    #[arg(long, global = true, env = "WHEEL_TOKEN_FILE")]
    token_file: Option<PathBuf>,
    /// Send the command to this paired server, by label or id (`wheel server list`); `local` is
    /// this machine's wheeld. Ids of panes, spaces and agents belong to the server that made them.
    /// A folder or file on another machine is resolved there: give its absolute path on it.
    #[arg(long, global = true)]
    server: Option<String>,
    /// Print the guide to driving Wheel with this command, for an AI agent to read, and exit.
    #[arg(long)]
    skill: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

/// The guide `wheel --skill` prints.
const SKILL: &str = include_str!("skill.md");

#[derive(Subcommand)]
enum Command {
    /// Link this `wheel` into ~/.local/bin (or --dir) so agents outside Wheel can run it, or with
    /// --status say whether that link is there and on PATH. Needs no daemon.
    Install {
        /// Only report: `installed`, `elsewhere` (another wheel is there), `missing` or `not on PATH`.
        #[arg(long)]
        status: bool,
        /// Where to put the link instead of ~/.local/bin.
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Print the daemon's state as JSON: its terminals, spaces, permissions, usage, and `agents`,
    /// each agent's command with whether its program was found, where, and why not.
    Status {
        /// Accepted for symmetry with the other commands; the output is always JSON.
        #[arg(long)]
        json: bool,
    },
    /// Restart wheeld in place: it re-executes the program it was started as (after a deploy, the
    /// new version) and every terminal keeps running, with its shell, job and screen; agents
    /// restart and clients reconnect. Exits 0 once wheeld has taken the request.
    Restart {
        /// Run the version a deploy staged on a Linux host instead: its restart step moves
        /// `current` to it, re-executes wheeld and rolls back when it does not answer within 30 s
        /// (`journalctl --user -u <instance>-update` on the host has its report).
        #[arg(long)]
        staged: bool,
    },
    /// Show a toast on every attached Mac client, and print its id. Exits 0 when the daemon sent it;
    /// the daemon keeps nothing, so a client attached later does not see it, and the phone shows none.
    Notify {
        /// What the toast says.
        text: Option<String>,
        /// The colour and weight: `notice` (green), `warning` (orange) or `error` (red).
        #[arg(long, value_enum, default_value_t = NotifyLevel::Notice)]
        level: NotifyLevel,
        /// A name for the toast; sending the same id again replaces it. Default: `notify-<unix ms>`.
        #[arg(long)]
        id: Option<String>,
        /// The pane the focus and close buttons act on.
        #[arg(long)]
        pane: Option<String>,
        /// A button on the toast, repeatable: `focus` or `close` (the pane `--pane` names), or
        /// `Label=command`, which runs the command in this folder when clicked.
        #[arg(long = "button")]
        buttons: Vec<String>,
        /// Take the toast with this id down instead of showing one.
        #[arg(long, conflicts_with_all = ["text", "id", "pane", "buttons"])]
        clear: Option<String>,
    },
    /// Every shown agent's accounts: each rate-limit window the provider reported (id, percentage,
    /// reset time, length), billing, email, source and age, then the rows the usage strip shows.
    /// Exits 3 when any account's reading is stale or missing.
    Usage,
    /// The window's bottom row: the built-in usage strip, for a `[strip] command` to
    /// print or include.
    #[command(subcommand)]
    Strip(StripCommand),
    /// Remote access to the daemon.
    #[command(subcommand)]
    Remote(RemoteCommand),
    /// The servers this `wheel` is paired with, kept in ~/.wheel/servers.toml with each credential
    /// in the Keychain. Needs no daemon but the ones it pairs with or checks.
    #[command(subcommand)]
    Server(ServerCommand),
    /// Push notifications to the paired phone.
    #[command(subcommand)]
    Push(PushCommand),
    /// Terminals.
    #[command(subcommand)]
    Term(TermCommand),
    /// Agents, by the name their agent pane carries (e.g. `w5`).
    #[command(subcommand)]
    Agent(AgentCommand),
    /// Permission requests waiting on a person.
    #[command(subcommand)]
    Perm(PermCommand),
    /// Spaces: one per project, each a split tree of panes.
    #[command(subcommand)]
    Space(SpaceCommand),
    /// Sessions: named groups of spaces. Every space is in exactly one.
    #[command(subcommand)]
    Session(SessionCommand),
    /// The Mac app's windows. They need the Mac app to be running.
    #[command(subcommand)]
    Window(WindowCommands),
    /// The attached clients (Mac windows, phones) and what each shows.
    #[command(subcommand)]
    Client(ClientCommand),
    /// Panes inside a space.
    #[command(subcommand)]
    Pane(PaneCommand),
    /// Say what this pane's agent is working on, for the work artifact and `status --json` to show.
    #[command(subcommand)]
    Work(WorkCommand),
    /// Files on the daemon's machine, as a chat reply's file links read them.
    #[command(subcommand)]
    File(FileCommand),
    /// Artifacts: a page a web pane can show, named by an entry in a wheel.toml.
    #[command(subcommand)]
    Artifact(ArtifactCommand),
    /// Plugins: packages of Luau pane scripts, each a folder holding a wheel-plugin.toml.
    #[command(subcommand)]
    Plugin(PluginCommand),
    /// What links name, as the plugins that preview them say.
    #[command(subcommand)]
    Link(LinkCommand),
    /// Wheel's own settings, from wheel.toml: a project's over this machine's.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Saved looks for the terminal or the chat: a named copy of that area's settings.
    #[command(subcommand)]
    Preset(PresetCommand),
    /// The text agents are given, and the person's own guidance files that follow it.
    #[command(subcommand)]
    Guidance(GuidanceCommand),
    /// Merged streams: a `[streams.<group>]` table in wheel.toml names commands whose output
    /// wheeld merges into one stream, held 2 seconds and ordered by arrival, and writes to a file.
    #[command(subcommand)]
    Stream(StreamCommand),
    /// The window's title-row buttons: list them or press one.
    #[command(subcommand)]
    Title(TitleCommand),
    /// The browser bookmarks a pane's ⋯ lists: `[[bookmarks]]` in this machine's `wheel.toml` and the pane's project's.
    #[command(subcommand)]
    Bookmark(BookmarkCommand),
    /// Plugin storage: the JSON values plugins save through wheeld, by plugin, scope and key,
    /// for inspecting and testing them. A secret value shows as null.
    #[command(subcommand)]
    Store(StoreCommand),
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum StoreScopeArg {
    Pane,
    Space,
    Folder,
    Plugin,
}

/// Which plugin's values, in which scope.
#[derive(clap::Args)]
struct StoreAt {
    /// The plugin's id.
    plugin: String,
    /// The scope: `pane`, `space`, `folder` or `plugin`.
    #[arg(long, value_enum, default_value_t = StoreScopeArg::Plugin)]
    scope: StoreScopeArg,
    /// The pane id, space id or folder path the scope names. Default: the calling pane, its
    /// space, or the current folder; a `plugin` scope takes none.
    #[arg(long)]
    id: Option<String>,
}

#[derive(Subcommand)]
enum StoreCommand {
    /// Save a JSON value under a key, replacing what the key held.
    Put {
        #[command(flatten)]
        at: StoreAt,
        key: String,
        /// The value, as JSON (`7`, `'"text"'`, `'{"a":1}'`).
        value: String,
        /// Keep the value from every pane and every client: get and list show it as null.
        #[arg(long)]
        secret: bool,
        /// Delete the value this many seconds from now.
        #[arg(long, value_name = "SECS")]
        delete_after: Option<u64>,
    },
    /// Print the JSON value saved under a key. Exits 1 when none is saved.
    Get {
        #[command(flatten)]
        at: StoreAt,
        key: String,
    },
    /// List values, newest first: one `key<TAB>value` line each, and `next: <cursor>` on
    /// stderr when there are more.
    List {
        #[command(flatten)]
        at: StoreAt,
        /// Only keys starting with this.
        #[arg(long, default_value = "")]
        prefix: String,
        /// Values per page (50 when absent, at most 500).
        #[arg(long)]
        limit: Option<u32>,
        /// Start after this cursor, from an earlier page's `next:`.
        #[arg(long)]
        cursor: Option<String>,
        /// Print the page as JSON: `entries` (key, value, secret, delete_after, updated) and `cursor`.
        #[arg(long)]
        json: bool,
    },
    /// Delete the value saved under a key. Exits 1 when none was saved.
    Delete {
        #[command(flatten)]
        at: StoreAt,
        key: String,
    },
    /// The number of values and their bytes for each plugin, scope and scope id.
    Usage {
        /// Only this plugin's.
        #[arg(long)]
        plugin: Option<String>,
        /// Print the rows as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum BookmarkCommand {
    /// List the bookmarks for a pane: this machine's entries, then the project's, a project entry
    /// replacing the machine's with the same `url`.
    Ls {
        /// The pane; the calling pane when omitted.
        #[arg(long)]
        pane: Option<String>,
        /// Print the list as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum TitleCommand {
    /// List the space's title-row buttons: this machine's `[[title.button]]` entries merged with
    /// the project's by id, each with the state its `state` command last printed (ADR-0037).
    Ls {
        /// The space; the space of the calling pane, else required.
        #[arg(long)]
        space: Option<String>,
        /// Print the list as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Press a title-row button: wheeld runs its `command` in the space's directory.
    Press {
        /// The button's id.
        id: String,
        /// The space; the space of the calling pane, else required.
        #[arg(long)]
        space: Option<String>,
    },
}

#[derive(Subcommand)]
enum StripCommand {
    /// The built-in usage strip from the last readings: one row per metered window, or with
    /// --text the whole strip as one line in ANSI colours, as a `[strip] command` prints it.
    Usage {
        #[arg(long)]
        text: bool,
    },
}

#[derive(Subcommand)]
enum StreamCommand {
    /// List the groups of the space's `[streams]` (a project's over this machine's): each source,
    /// its problems and whether the group runs.
    Ls {
        /// The space; the space of the calling pane, else required.
        #[arg(long)]
        space: Option<String>,
        /// Print the list as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Start a group and print the file its lines are written to. A group already running is
    /// left running and its file printed.
    Start {
        group: String,
        #[arg(long)]
        space: Option<String>,
    },
    /// Stop a group, killing every source's process group.
    Stop {
        group: String,
        #[arg(long)]
        space: Option<String>,
    },
    /// Print a group's merged lines: `<time> [<source>] <text>`, oldest first.
    Tail {
        group: String,
        /// Only lines emitted in the last this long: `2s`, `2m`, `1h`, or milliseconds as
        /// `500ms`.
        #[arg(long, value_parser = parse_since)]
        since: Option<u64>,
        /// Keep printing new lines until interrupted or the group stops.
        #[arg(long)]
        follow: bool,
        /// Print each line as JSON: occurred, arrived, source, text, time.
        #[arg(long)]
        json: bool,
        #[arg(long)]
        space: Option<String>,
    },
}

fn parse_frame(text: &str) -> Result<wheel_proto::PaneFrame, String> {
    wheel_proto::PaneFrame::parse(text)
        .ok_or_else(|| format!("{text:?} is not x,y,width,height with a width and height above 0"))
}

/// `2s`, `2m`, `1h` or `500ms` as milliseconds.
fn parse_since(text: &str) -> Result<u64, String> {
    let (number, unit) = text.split_at(text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len()));
    let number: u64 = number
        .parse()
        .map_err(|_| format!("{text:?} is not a duration like 2s, 2m or 1h"))?;
    let per = match unit {
        "ms" => 1,
        "s" => 1000,
        "m" => 60_000,
        "h" => 3_600_000,
        _ => return Err(format!("{text:?} is not a duration like 2s, 2m or 1h")),
    };
    number
        .checked_mul(per)
        .ok_or_else(|| format!("{text:?} is too long a duration"))
}

#[derive(Subcommand)]
enum PushCommand {
    /// Send every phone that registered a push token a test notification for `event`
    /// (needs_you, failed or turn_done), whether or not `push.events` lists it. Prints how it
    /// went; exits non-zero with the reason when nothing was sent (no phone registered, the push
    /// key unset, Apple refusing).
    Test { event: String },
    /// Send every phone that registered a push token a notification with these words, whatever
    /// `push.events` lists. Exits non-zero with the reason when nothing was sent.
    Send {
        #[arg(long)]
        title: String,
        #[arg(long)]
        body: String,
        /// The pane a tap opens.
        #[arg(long)]
        pane: Option<String>,
    },
}

#[derive(Subcommand)]
enum RemoteCommand {
    /// Print how a remote client reaches the daemon: the `remote.listen` setting, the addresses
    /// to dial, the port and the certificate fingerprint to pin; "remote access is off" when the
    /// setting is empty.
    Info,
    /// Make a one-time pairing token (good for five minutes) and print the pairing code a phone
    /// scans or pastes: `{url, token, cert_sha256}` as JSON.
    Pair {
        /// The address the code names, one of those `info` lists; a Tailscale address when there
        /// is one, else the first IP.
        #[arg(long)]
        address: Option<String>,
        /// Also print the code as a QR in Unicode blocks, below the JSON line, for a phone to scan.
        #[arg(long)]
        qr: bool,
    },
    /// List the paired devices: id, name, when each last connected and whether it is connected now.
    /// A device unused for 30 days is removed and has to pair again.
    Devices {
        #[arg(long)]
        json: bool,
    },
    /// Forget a paired device: its credential stops working and its connections close. A tailnet
    /// device is a machine: revoking it refuses every client on that machine (its app, its
    /// `wheel`, a simulator it runs), each listed as revoked until `remote allow`. Prints every
    /// device that stopped.
    Revoke { id: String },
    /// Let a revoked tailnet device back in.
    Allow { id: String },
    /// Print, as one JSON line, how a client that reached this machine over ssh connects to its
    /// wheeld: `{port, token, server, name}` for the local listener. Starts the installed wheeld
    /// when none answers. Clients run it on the far end of an `ssh://` address (ADR-0062).
    Local,
}

#[derive(Subcommand)]
enum ServerCommand {
    /// The servers: label, id, address and whether each is enabled; `local` first.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Connect to every enabled server and say whether it answers as the wheeld it paired with,
    /// with its name and platform. Exits 5 when any enabled server does not.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Pair with a server: take the pairing code `wheel remote pair` prints on it, exchange it for
    /// a credential, pin its certificate and record its id. Pairing again with a server already
    /// listed keeps its label and replaces its address, certificate and credential.
    Add {
        /// The pairing code, `{url, token, cert_sha256}` as JSON, `-` to read it from stdin, or an
        /// `ssh://[user@]host[:port]` address reached with this machine's ssh.
        code: String,
        /// What to call it; defaults to its name in lowercase, made of letters, digits and `-`.
        #[arg(long)]
        label: Option<String>,
    },
    /// Give a server a new label; its id still names it.
    Rename { server: String, label: String },
    /// Forget a server and its credential. The server still lists this device until
    /// `wheel remote revoke <device>` runs on it.
    Remove { server: String },
    /// Let commands and `status` reach a server again.
    Enable { server: String },
    /// Keep a server listed but refuse `--server` to it and skip it in `status`.
    Disable { server: String },
    /// The Mac app's own server list: the running app connects to a server added here and drops
    /// one removed, with no relaunch.
    #[command(subcommand)]
    App(AppServerCommand),
}

#[derive(Subcommand)]
enum AppServerCommand {
    /// The servers the Mac app lists: label, id and addresses.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Give the Mac app a server this `wheel` lists (`wheel server add` first for a new one): its
    /// ssh and tailnet addresses, replacing the app's entry with that id.
    Add { server: String },
    /// Take a server off the Mac app's list; the app drops its connection.
    Remove { server: String },
}

#[derive(Subcommand)]
enum GuidanceCommand {
    /// Print what an agent is given when its pane starts: Wheel's brief, then the person's
    /// guidance for every agent, then the agent's own. The real brief has the pane's artifacts
    /// and seat line between Wheel's brief and the guidance; they differ per pane and are not here. For
    /// Claude it ends with the voice line each turn carries while voice mode talks to the agent, and
    /// the brief of the voice agent that speaks for it then.
    Show {
        /// The agent (claude, codex, pi); without it only the guidance for every agent follows the brief.
        #[arg(long)]
        agent: Option<String>,
    },
    /// Print the absolute path of the guidance file for every agent, or for `--agent`, and make
    /// it empty if it is missing.
    Path {
        #[arg(long)]
        agent: Option<String>,
    },
}

#[derive(Subcommand)]
enum PresetCommand {
    /// Print every saved preset; `*` marks one whose values are in force on this machine.
    Ls {
        /// Print the records as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Keep this machine's settings for an area under a name, replacing a preset of that name.
    Save {
        /// terminal, chat or interface.
        area: String,
        name: String,
    },
    /// Write a preset's values into this machine's wheel.toml.
    Use {
        /// terminal, chat or interface.
        area: String,
        name: String,
    },
    /// Remove a preset.
    Rm {
        /// terminal, chat or interface.
        area: String,
        name: String,
    },
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Print every setting, its value, and which wheel.toml that value came from.
    Ls {
        /// The space whose wheel.toml is the project layer; the space of the calling pane, else only this machine's.
        #[arg(long)]
        space: Option<String>,
        /// Print the records as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print the absolute path of this machine's wheel.toml and of the named (or calling pane's) space's.
    Path {
        /// The space whose wheel.toml is the project layer; the space of the calling pane, else only this machine's.
        #[arg(long)]
        space: Option<String>,
        /// Print the paths as JSON: `{"machine": ..., "project": ...}`.
        #[arg(long)]
        json: bool,
    },
    /// Print one setting's value in force.
    Get {
        /// The setting's key, e.g. `browser.homepage`.
        key: String,
        #[arg(long)]
        space: Option<String>,
        /// Print the record as JSON rather than the bare value.
        #[arg(long)]
        json: bool,
    },
    /// Write one setting, into a project's wheel.toml or this machine's.
    Set {
        /// The setting's key, e.g. `browser.homepage`.
        key: String,
        /// The value to write.
        value: String,
        /// Write the wheel.toml of this space's directory; the space of the calling pane, else only this machine's.
        #[arg(long)]
        space: Option<String>,
        /// Write this machine's wheel.toml (~/.wheel/wheel.toml) instead.
        #[arg(long)]
        machine: bool,
        /// Print the settings as JSON once written.
        #[arg(long)]
        json: bool,
    },
    /// Print the folders an agent (claude, codex or pi) could run with as its home, each marked
    /// `valid` (holds the agent's data), `empty` (a new login), `missing` or `not_folder`; with
    /// `--path`, also what that one path is. An empty `--path` asks about the agent's default.
    Homes {
        /// claude, codex or pi.
        agent: String,
        #[arg(long)]
        path: Option<String>,
        /// Print the reply as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Wait for the next settings broadcast, the one every connection hears after a write or a
    /// removal; print the space it was resolved for and each setting's value and origin.
    Watch {
        /// Seconds to wait (0 to 3600); exit 3 if no broadcast arrives.
        #[arg(long, default_value_t = 10.0, value_parser = parse_timeout)]
        timeout: f64,
        /// Print the broadcast as JSON: `{"space": ..., "settings": [...]}`.
        #[arg(long)]
        json: bool,
    },
    /// Remove one setting from a project's wheel.toml or this machine's, so the layer below is
    /// in force: this machine's value under a project's, wheel's default under the machine's.
    Unset {
        /// The setting's key, e.g. `browser.homepage`.
        key: String,
        /// Change the wheel.toml of this space's directory; the space of the calling pane, else only this machine's.
        #[arg(long)]
        space: Option<String>,
        /// Change this machine's wheel.toml (~/.wheel/wheel.toml) instead.
        #[arg(long)]
        machine: bool,
        /// Print the settings as JSON once removed.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum LinkCommand {
    /// Print the card a machine or built-in plugin's [[link]] gives for an address.
    Preview {
        /// A URL or a path, as a chat reply writes it.
        address: String,
        /// The space a relative address is read from; the space of the calling pane, else none.
        #[arg(long)]
        space: Option<String>,
        /// Print the record as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum PluginCommand {
    /// Print every plugin package a space can use, project then machine then built-in, with its
    /// panes. The first package carrying an id is the one that id means.
    Ls {
        /// The space whose project plugins are listed; the space of the calling pane, else none.
        #[arg(long)]
        space: Option<String>,
        /// Print the records as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print what an agent needs to use one plugin: each of its panes with what it is for, and
    /// each action an agent may call with what it does and takes. Starts the plugin's backend
    /// when an action needs it. Open a pane with `wheel pane kind <pane> plugin --plugin <id>
    /// --plugin-pane <pane id>`; call an action with `wheel plugin action "$WHEEL_PANE" <id>.<name>
    /// --args-file <file>`.
    Describe {
        /// The plugin's id.
        plugin: String,
        /// The space the plugin is resolved in; the space of the calling pane, else none.
        #[arg(long)]
        space: Option<String>,
        /// Print the record as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print a plugin backend's log: its stderr (and stdout over a unix socket) and its `log`
    /// messages.
    Logs {
        /// The plugin's id.
        plugin: String,
        /// The space the plugin is resolved in; the space of the calling pane, else none.
        #[arg(long)]
        space: Option<String>,
        /// Print only the last N lines.
        #[arg(long)]
        tail: Option<usize>,
    },
    /// Restart a plugin's backend: stop its process if one runs, start a new one (or start one
    /// when none does) and wait until it answers `initialize`. Panes keep reading their feeds.
    Restart {
        /// The plugin's id.
        plugin: String,
        /// The space the plugin is resolved in; the space of the calling pane, else none.
        #[arg(long)]
        space: Option<String>,
    },
    /// Read a feed as plugin pane PANE does and print each `feed_update` as one JSON line: the
    /// whole value first, then each change. Starts the plugin's backend if it is not running.
    Feed {
        /// A plugin pane, which names the space the feed's plugin is resolved in; or
        /// `plugin:<plugin>/<pane>`, which reads this machine's plugin as that `[[pane]]` entry may.
        pane: String,
        /// The feed: `<plugin>.<name>`, or `wheel.spaces`, `wheel.panes`, `wheel.agents`.
        feed: String,
        /// The feed's params, as JSON.
        #[arg(long, default_value = "{}")]
        params: String,
        /// Stop after N messages; without it, run until interrupted.
        #[arg(long)]
        count: Option<usize>,
    },
    /// Invoke an action as plugin pane PANE does and print the backend's result as one JSON
    /// line. Starts the plugin's backend if it is not running. An agent pane, or a terminal pane
    /// an agent runs in, may invoke the actions a plugin's `[agent] actions` grant:
    /// `wheel plugin action "$WHEEL_PANE" <plugin>.<name>`.
    Action {
        /// A plugin pane, an agent pane, or a terminal pane an agent runs in; it names the space the action's plugin is resolved in.
        /// `plugin:<plugin>/<pane>` invokes this machine's plugin as that `[[pane]]` entry may.
        pane: String,
        /// The action: `<plugin>.<name>`.
        action: String,
        /// The action's arguments, as JSON.
        #[arg(long, default_value = "null", conflicts_with = "args_file")]
        args: String,
        /// Read the action's arguments, as JSON, from this file (`-` for standard input).
        #[arg(long, value_name = "FILE")]
        args_file: Option<String>,
    },
    /// Print the unix socket a plugin's backend serves video stream STREAM on, as plugin pane
    /// PANE's `VideoStream` asks for it (ADR-0053). Starts the plugin's backend if it is not running.
    Stream {
        /// A plugin pane whose `reads` match the stream; it names the space the plugin is resolved in.
        pane: String,
        /// The stream: `<plugin>.<name>`.
        stream: String,
    },
}

#[derive(Subcommand)]
enum ArtifactCommand {
    /// Make an artifact — a folder holding an index.html, and its entry in the scope's wheel.toml —
    /// and print the folder's absolute path. With --page, make only the entry and print the page.
    New {
        /// One plain name, never a path.
        name: String,
        /// Which root to put it under: project (in the project's directory, the default) or machine
        /// (every project on this machine).
        #[arg(long, value_parser = wheel_proto::from_wire::<ArtifactScope>)]
        scope: Option<ArtifactScope>,
        /// The space whose wheel.toml holds a project artifact's entry; the space of the calling pane, else required.
        #[arg(long)]
        space: Option<String>,
        /// The folder to make, anywhere; relative to this directory. With none, the space's
        /// .wheel/artifacts/<name>, or artifacts/<name> beside the machine wheel.toml for machine.
        #[arg(long)]
        path: Option<PathBuf>,
        /// Delete the artifact when this agent pane's agent ends. Needs WHEEL_PANE, so run it
        /// from an agent pane; cannot be combined with --path. Without it nothing is deleted.
        #[arg(long)]
        ends_with_agent: bool,
        /// Delete the artifact this long after it is made: a whole number and a unit, s, m, h or
        /// d (30m, 2h, 7d). Cannot be combined with --path. Without it nothing is deleted.
        #[arg(long, value_parser = parse_duration)]
        expires: Option<u64>,
        /// Make a post instead: a folder holding only the files given, drawn by this artifact's
        /// page (for example `markdown`), with no page of its own. Images and videos a markdown file points
        /// at are copied with it.
        #[arg(long, visible_alias = "as", requires = "files")]
        renderer: Option<String>,
        /// The agent pane a page's Send types its answer into (a chat agent as a message, a
        /// terminal as keystrokes and Enter). Pass your own pane: `--reply-to "$WHEEL_PANE"`.
        #[arg(long)]
        reply_to: Option<String>,
        /// An http(s) URL the daemon POSTs a page's Send to, as JSON `{post, pane, submitted}`.
        #[arg(long)]
        notify: Option<String>,
        /// One sentence saying what the page is for, shown by `artifact ls` and the pane picker so
        /// an agent can match the artifact to a turn.
        #[arg(long)]
        description: Option<String>,
        /// Register a page that is already served (an http(s) URL) instead of making a folder:
        /// showing the artifact in a pane opens a browser pane on it. wheel does not start the
        /// server behind it. Not `--url`, which is the daemon's address.
        #[arg(id = "page", long = "page", conflicts_with_all = ["path", "ends_with_agent", "expires", "renderer", "reply_to", "notify"])]
        url: Option<String>,
        /// The files a post holds; each must be named here or, for a markdown file's images and videos,
        /// pointed at from it.
        files: Vec<PathBuf>,
    },
    /// Register a page that already exists — a folder holding index.html, or one HTML file —
    /// as an artifact, from wherever it is: write its entry into the scope's wheel.toml, touch
    /// nothing in its folder, and print the record.
    Add {
        /// The folder or HTML file; relative to this directory.
        path: PathBuf,
        /// One plain name. With none, the folder's name, or the file's without its extension.
        #[arg(long)]
        name: Option<String>,
        /// Whose wheel.toml holds the entry: project (the space's, the default) or machine (every
        /// project on this machine).
        #[arg(long, value_parser = wheel_proto::from_wire::<ArtifactScope>)]
        scope: Option<ArtifactScope>,
        /// The space whose wheel.toml holds a project entry; the space of the calling pane, else required.
        #[arg(long)]
        space: Option<String>,
        /// Shown wherever the artifact is listed; the name with none.
        #[arg(long)]
        title: Option<String>,
        /// One sentence saying what the page is for.
        #[arg(long)]
        description: Option<String>,
        /// A refresh command, run in the space's directory.
        #[arg(long)]
        command: Option<String>,
        /// Seconds between timed refreshes; needs --command.
        #[arg(long)]
        every: Option<u64>,
        /// Print the record as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Delete an artifact's entry from its wheel.toml, leaving every file it names where it is,
    /// and print the folder it named.
    Remove {
        name: String,
        /// Whose wheel.toml to delete it from. With none, the scope the bare name resolves to.
        #[arg(long, value_parser = wheel_proto::from_wire::<ArtifactScope>)]
        scope: Option<ArtifactScope>,
        #[arg(long)]
        space: Option<String>,
    },
    /// Make an ad hoc artifact permanent in the `project` or `machine` scope: its entry stops
    /// expiring, and its folder stays where it is. Waits for a
    /// person to allow it in Wheel; a denial changes nothing.
    Promote {
        name: String,
        /// Where it lives now. With none, the scope the bare name resolves to.
        #[arg(long, value_parser = wheel_proto::from_wire::<ArtifactScope>)]
        scope: Option<ArtifactScope>,
        /// Where it goes: `project` or `machine`.
        #[arg(long, value_parser = wheel_proto::from_wire::<ArtifactScope>)]
        to: ArtifactScope,
        #[arg(long)]
        space: Option<String>,
        /// The pane the request is shown on.
        #[arg(long, env = "WHEEL_PANE")]
        from: Option<String>,
    },
    /// Print every artifact of every scope, with its folder, title and any problems.
    Ls {
        #[arg(long)]
        space: Option<String>,
        /// Print the records as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run the refresh command of the artifact a web pane shows, now, and print the run. Exits 1 when
    /// the run failed — a non-zero exit status, a refusal, or a command that would not start.
    Refresh {
        /// The web pane to refresh for; its data directory is what the command writes.
        pane: String,
        /// Print the runner as JSON.
        #[arg(long)]
        json: bool,
        /// Seconds to wait for the run, a person's answer included (0 to 3600).
        #[arg(long, default_value_t = 120.0, value_parser = parse_timeout)]
        timeout: f64,
    },
    /// Print the values the page of a web pane has stored (`wheel.set(key, value)` in the page) as
    /// JSON: one key's value, or an object of all of them. With `--wait`, blocks until the key is
    /// written, so an agent can post a question into the page and wait for the answer. Exits 3
    /// when the wait ran out, 1 when a key is not stored and `--wait` is not given.
    State {
        pane: String,
        key: Option<String>,
        /// Wait for the key to be written (needs a key).
        #[arg(long, requires = "key")]
        wait: bool,
        /// Seconds to wait (0 to 3600).
        #[arg(long, default_value_t = 60.0, value_parser = parse_timeout)]
        timeout: f64,
    },
    /// Push one JSON value (from a file, or `-` for stdin) into the running page of a web pane,
    /// without reloading it. The page receives it through `wheel.onData(fn)`; a page that loads
    /// later receives the latest value.
    Data {
        pane: String,
        /// A file holding one JSON value, or `-` for stdin.
        file: String,
    },
    /// Print the folder every page's `.wheel/` files are served from, and the files in it that
    /// differ from wheeld's built-in copy.
    Files {
        /// Write the built-in copy over those files, keeping what each held under replaced/.
        #[arg(long)]
        update: bool,
    },
    /// Built-in artifacts: pages wheeld carries and installs for every project on this machine.
    #[command(subcommand)]
    Builtin(BuiltinCommand),
    /// Print one artifact's record.
    Show {
        name: String,
        /// Which root it is under. With none, project if it has it, else machine.
        #[arg(long, value_parser = wheel_proto::from_wire::<ArtifactScope>)]
        scope: Option<ArtifactScope>,
        #[arg(long)]
        space: Option<String>,
        /// Print the record as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum BuiltinCommand {
    /// Print each built-in: the version wheeld carries, the version installed, and any installed
    /// file a person edited.
    Ls {
        /// Print the records as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Install a built-in into this machine's artifacts folder, with its machine entry.
    Install { name: String },
    /// Write the version wheeld carries over the installed one. With an edited file and neither
    /// flag, print each edited file's diff, change nothing and exit 1.
    Update {
        name: String,
        /// Leave edited files as they are.
        #[arg(long, conflicts_with = "replace_edited")]
        keep_edited: bool,
        /// Overwrite edited files with the new version.
        #[arg(long)]
        replace_edited: bool,
    },
    /// Remove an installed built-in: its machine entry, its folder and Wheel's record of it.
    Remove { name: String },
}

#[derive(Subcommand)]
enum ClientCommand {
    /// Print every attached client and, for each of its windows, the session, space and pane it
    /// shows. wheeld keeps no view of its own: each client reports its own.
    Ls {
        /// Print the clients as a JSON array of {client, connection, windows}.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum SessionCommand {
    /// Print each session, in order, with its id, name and spaces.
    Ls {
        /// Print the sessions as a JSON array of {id, name, spaces}.
        #[arg(long)]
        json: bool,
    },
    /// Make an empty session and print its id.
    New { name: String },
    /// Name a session. A session is named by id or name.
    Rename { session: String, name: String },
    /// Close a session, every space in it and every pane in those.
    Close { session: String },
    /// Put a session at a position among the sessions (0 is first).
    Reorder { session: String, index: usize },
    /// Move a space (id or name) into a session, to the end of it or to `--index`. Nothing in the
    /// space stops.
    Move {
        space: String,
        session: String,
        #[arg(long)]
        index: Option<usize>,
    },
}

#[derive(Subcommand)]
enum SpaceCommand {
    /// Even every pane of a space's grid and popped-out windows, letting go of placed dividers.
    Equalize { space: String },
    /// Print every space and its pane tree as JSON.
    Ls {
        /// Print a flat JSON array of {id, name, cwd, status, panes} instead, `panes` being the
        /// ids of the space's panes.
        #[arg(long)]
        json: bool,
    },
    /// Print each space's status (needs_you, stopped, working or idle) and its waiting count,
    /// then one indented line per pane.
    Status,
    /// Make a space and print its id. Its first pane starts in the home folder of the machine
    /// running wheeld, or in `--dir`.
    New {
        /// The folder the first pane starts in. Defaults to home.
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Defaults to the first pane's folder name, else `Space N`.
        #[arg(long)]
        name: Option<String>,
        /// Ask every client to show the new space. Without it the Mac app adds the space to the
        /// focused window as a tab and leaves the one shown as it is.
        #[arg(long)]
        focus: bool,
        /// The pane making the space; the space joins that pane's session. Defaults to
        /// `$WHEEL_PANE`.
        #[arg(long, env = "WHEEL_PANE")]
        pane: Option<String>,
        /// The session to join (id or name); wins over the pane. Without either, the first
        /// session.
        #[arg(long)]
        session: Option<String>,
    },
    /// Print the folders panes were opened in, newest first.
    Recent {
        /// Print them as a JSON array of {dir, opened_ms}.
        #[arg(long)]
        json: bool,
    },
    /// List the folders a pane can open in: the subfolders of a path. With no path, each browsing
    /// root (the `spaces.roots` setting) and its subfolders.
    Browse {
        /// A folder on the daemon's machine; `~` is the daemon user's home.
        path: Option<String>,
        /// Print JSON: {path, dirs} for a path, an array of them for the roots.
        #[arg(long)]
        json: bool,
    },
    /// Close a space and every pane in it.
    Close { id: String },
    /// Ask every client to show a space. wheeld keeps no active space; each client shows its own.
    Focus { id: String },
    /// Name a space; the name is saved and every client shows it. A space is named by id or name.
    Rename { space: String, name: String },
    /// Put a space in a Mac window. Needs the Mac app.
    Move { space: String, to: String },
    /// List every process the space's panes started: pid, pane, agent, CPU, memory, age and command.
    Ps {
        /// A space, by id or name.
        space: String,
        /// Print the rows as a JSON array.
        #[arg(long)]
        json: bool,
    },
    /// Stop one process `space ps` lists (SIGTERM; SIGKILL with --force).
    Kill {
        space: String,
        pid: u32,
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
enum WindowCommands {
    /// List the Mac app's windows and the spaces in each, the spaces of sessions no window shows, then each little
    /// window with its space and the main window it belongs to.
    Ls {
        /// Print the windows as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Open a window and print its id.
    New {
        #[arg(long)]
        name: Option<String>,
        /// A space to open in it, by id or name.
        #[arg(long)]
        space: Option<String>,
    },
    /// Name a window, by id or name; an empty name clears it.
    Rename { window: String, name: String },
    /// Close a window; its session keeps running.
    Close { window: String },
}

#[derive(Subcommand)]
enum PaneCommand {
    /// Print every pane, one per line: its space, id, kind and site (grid, popped or
    /// backgrounded), then its name, or the title its program set, when it has one.
    Ls {
        /// Print the panes as a JSON array of {space, pane, kind, site, name, title}.
        #[arg(long)]
        json: bool,
    },
    /// Print the panes beside a pane, one per line: which side they are on (left, right, up or
    /// down), id, kind and what they show (a browser's URL, an artifact's name, a terminal's
    /// directory and agent).
    ///
    /// The pane is `$WHEEL_PANE` unless one is named. A pane that reaches along a side of it counts
    /// for that side, so a tall pane on the right is the neighbour on the right of every pane that
    /// touches it.
    Near {
        /// The pane to look around. Defaults to the pane this runs in.
        #[arg(env = "WHEEL_PANE")]
        pane: String,
        /// Print the neighbours as a JSON array of {side, pane, kind, shows}.
        #[arg(long)]
        json: bool,
    },
    /// Split a pane and print the new (empty) pane's id. The new pane starts in the split pane's
    /// folder. With no side, the `panes.placement`
    /// setting chooses it and the output reads `<new pane> placed by <strategy>`.
    Split {
        pane: String,
        /// Side the new pane goes on: left, right, up or down.
        #[arg(value_parser = wheel_proto::from_wire::<Dir>)]
        dir: Option<Dir>,
        /// Ask every client to show the new pane. Without it no client's view changes.
        #[arg(long)]
        focus: bool,
        /// Make the new pane popped out (its own floating window) instead of beside the pane.
        #[arg(long, conflicts_with_all = ["background", "dir"])]
        pop: bool,
        /// Make the new pane backgrounded (running, shown nowhere) instead of beside the pane.
        #[arg(long, conflicts_with_all = ["pop", "dir"])]
        background: bool,
    },
    /// Split a pane and show a page (`--page`), an artifact (`--artifact`), a folder (`--dir`) or
    /// a file (`--file`) in the new pane; prints the new pane's id.
    Open {
        pane: String,
        /// Side the new pane goes on: left, right, up or down. With none, the `panes.placement`
        /// setting chooses it.
        #[arg(value_name = "SIDE", value_parser = wheel_proto::from_wire::<Dir>)]
        dir: Option<Dir>,
        /// A browser pane on this page. Not `--url`, which is the daemon's address.
        #[arg(long)]
        page: Option<String>,
        /// The browser pane's home, the page its Mac and phone browsers open at. With none, the
        /// page is the home; given, `--page` is not read.
        #[arg(long, requires = "page")]
        home: Option<String>,
        /// A web pane on this artifact.
        #[arg(long)]
        artifact: Option<String>,
        /// Which registry holds the artifact: project or machine. With none, the first with an entry.
        #[arg(long, value_parser = wheel_proto::from_wire::<ArtifactScope>)]
        scope: Option<ArtifactScope>,
        /// A files pane on this folder, on the server's machine: `.` is this directory. Named
        /// `--dir` as in `pane kind`; the positional above is the side the pane goes on.
        #[arg(long = "dir", id = "files_dir", value_name = "DIR", conflicts_with_all = ["page", "artifact", "file"])]
        files_dir: Option<String>,
        /// A files pane on this one file, with no tree, on the server's machine.
        #[arg(long, conflicts_with_all = ["page", "artifact"])]
        file: Option<String>,
        /// With `--dir`: the pane may change its folder from its path bar. Without it the folder is fixed.
        #[arg(long, requires = "files_dir")]
        browse: bool,
        /// Give the new pane the focus and show its space.
        #[arg(long)]
        focus: bool,
        /// Make the new pane popped out (its own floating window) instead of beside the pane.
        #[arg(long, conflicts_with_all = ["background", "dir"])]
        pop: bool,
        /// Make the new pane backgrounded (running, shown nowhere) instead of beside the pane.
        #[arg(long, conflicts_with_all = ["pop", "dir"])]
        background: bool,
    },
    /// Run a shell command in a new terminal pane split right of a pane, in the space's
    /// directory; prints the new pane's id.
    Run {
        pane: String,
        /// The command, typed into the new pane's shell (with `--exec`, run as the pane's process).
        command: String,
        /// Give the new pane the focus and show its space.
        #[arg(long)]
        focus: bool,
        /// Make the new pane popped out (its own floating window) instead of right of the pane.
        #[arg(long, conflicts_with = "background")]
        pop: bool,
        /// Make the new pane backgrounded (running, shown nowhere) instead of right of the pane.
        #[arg(long, conflicts_with = "pop")]
        background: bool,
        /// Run the command as the pane's own process, with no shell in front of it. The pane
        /// keeps its output when the command ends, `wheel pane exit` says how it ended, and a
        /// restart of wheeld never runs it again: the pane comes back as a plain shell and
        /// `pane exit` says it was lost.
        #[arg(long)]
        exec: bool,
    },
    /// Say how a terminal pane's process ended: `running`, `ended exited <code>`,
    /// `ended signaled <signal>`, `ended lost` (wheeld restarted while an `--exec` pane's
    /// command ran, so it has no exit code) or `gone` (no such pane). A pane not started with
    /// `pane run --exec` reports its shell's end. Exits 0 for every state.
    Exit {
        pane: String,
        /// Wait for the process to end first, up to `--timeout` seconds.
        #[arg(long)]
        wait: bool,
        /// How long `--wait` waits, in seconds; a wait that times out says `running`.
        #[arg(long, default_value_t = 3600, requires = "wait")]
        timeout: u64,
        /// Print `{"pane", "state", "how", "code", "signal"}` as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Toggle a pane between the grid and popped out (its own floating window over the grid). A
    /// grid or backgrounded pane is popped out; a popped-out pane returns to the grid, where
    /// `panes.placement` puts it. The pane keeps its id, process and scrollback. Prints where the
    /// pane is now.
    Pop { pane: String },
    /// Toggle a pane between the grid and backgrounded (running, shown nowhere). A grid or
    /// popped-out pane is backgrounded; a backgrounded pane returns to the grid, where
    /// `panes.placement` puts it. The pane keeps its id, process and scrollback. Prints where the
    /// pane is now.
    Background { pane: String },
    /// Move and size a popped-out pane's floating window. The frame is in points from the top
    /// left of the space's body; every pane of the popped tree takes it, every client moves the
    /// window there, and it is kept while the pane visits the grid. A pane in the grid or the
    /// tray is refused. `wheel pane ls --json` reports each popped pane's frame.
    Place {
        pane: String,
        /// x,y,width,height, such as 40,40,600,400.
        #[arg(long, value_parser = parse_frame)]
        frame: wheel_proto::PaneFrame,
    },
    /// Swap the places of two panes in one space.
    Swap { pane: String, with: String },
    /// Move a pane, keeping its id and its running process: beside a pane in any space, to the end
    /// of a space (`--end-of`), or into a new space after its own (`--new-space`). The split it
    /// left collapses; a space left with no pane closes, and a target space whose
    /// only pane is empty loses that empty pane.
    Move {
        pane: String,
        /// The pane to go beside, in any space.
        #[arg(requires = "dir", conflicts_with_all = ["end_of", "new_space"])]
        target: Option<String>,
        /// Side of the target the pane goes on: left, right, up or down.
        #[arg(value_parser = wheel_proto::from_wire::<Dir>)]
        dir: Option<Dir>,
        /// Put the pane at the end of this space (an id or a name).
        #[arg(long, value_name = "SPACE", conflicts_with = "new_space")]
        end_of: Option<String>,
        /// Put the pane in a new space made after its own.
        #[arg(long)]
        new_space: bool,
        /// With --new-space: the new space's name; default the folder's name.
        #[arg(long, requires = "new_space")]
        name: Option<String>,
        /// With --new-space: ask every client to show the new space.
        #[arg(long, requires = "new_space")]
        focus: bool,
    },
    /// Close a pane; closing a space's last pane closes the space, and a session left with no
    /// space closes too. A Files pane a client reports unsaved edits in is refused without --force.
    Close {
        pane: String,
        /// Close a Files pane that holds unsaved edits, dropping them.
        #[arg(long)]
        force: bool,
    },
    /// Make a mirror of a pane in a space: a pane that draws the source's live content, where
    /// typing and answering act on the source. It holds only the source's id and closes when the
    /// source does. Prints the mirror's id.
    Mirror {
        /// The pane to show, in any space of any session.
        source: String,
        /// The space the mirror goes in (an id or a name).
        #[arg(long)]
        space: String,
    },
    /// Start a terminal or an agent in a pane, whatever it showed going. Prints the pane and, for
    /// an agent, its agent name and state.
    ///
    /// Waits up to a minute for an agent to come up.
    Start {
        pane: String,
        #[arg(value_parser = wheel_proto::from_wire::<StartKind>)]
        kind: StartKind,
        /// For an agent: its first message. The command waits until the agent is ready or has
        /// given up, and fails with the daemon's error when it could not start.
        #[arg(long)]
        message: Option<String>,
        /// For an agent: which one to run, by name (see `agents` in `wheel status`). Without it,
        /// the `agent.default` setting names it. Fails, saying why, when its program is not found.
        #[arg(long)]
        agent: Option<String>,
        /// For an agent: the model to run, in the agent's own words (`sonnet`, `claude-sonnet-5-5`
        /// for Claude; a model id for Codex). Without it the agent's own default. A name Claude or
        /// Codex can check against its model list and does not know fails the command with the
        /// agent's error; a full Claude id or a pi model is the agent's to refuse at the first
        /// turn. `wheel status` shows the model each pane runs.
        #[arg(long)]
        model: Option<String>,
        /// For an agent: the permission mode to start in, in the agent's own terms. Claude Code:
        /// default, acceptEdits, auto, bypassPermissions, dontAsk, plan (its `--permission-mode`).
        /// Codex: untrusted, on-request, never (its approval policy). Fails, naming the valid
        /// ones, when the agent has no such mode. `wheel status --json` reports the mode each
        /// agent pane is in as `permission_mode`.
        #[arg(long)]
        permission_mode: Option<String>,
        /// For a Codex agent: its sandbox, read-only, workspace-write or danger-full-access.
        #[arg(long)]
        sandbox: Option<String>,
        /// For an agent: the directory it runs in, an absolute path to an existing directory, such
        /// as a git worktree. Without it, the pane's own folder. The pane keeps it across restarts.
        /// To start a worker in a worktree and message it: `wheel pane split <pane> right
        /// --background` prints a new pane id, `wheel pane start <new> agent --dir <worktree>
        /// --message "<task>"` starts the agent in it, `wheel agent send <new> "<text>"` messages
        /// it and `wheel agent wait`/`read` follow it.
        #[arg(long)]
        dir: Option<String>,
    },
    /// Show a pane's Claude Code, Codex or pi conversation the other way: `agent` turns a terminal
    /// running the agent into an agent pane on that conversation, `terminal` turns an agent pane
    /// into a terminal running `claude --resume`, `codex resume` or `pi --session` on it. The other
    /// view's process stops first; a switch during a running turn fails, saying why. With no view,
    /// changes nothing.
    ///
    /// Prints the view the pane is in and the conversation it shows, `-` for none.
    View {
        pane: String,
        /// The view to show the conversation in: agent or terminal.
        #[arg(value_parser = wheel_proto::from_wire::<PaneView>)]
        to: Option<PaneView>,
    },
    /// What a pane is: its kind and the fields a client's ⓘ popover lists (an agent pane's
    /// conversation id, agent and home; a terminal's directory and program; a web pane's
    /// artifact and folder; a browser's page). Takes a pane id or an agent pane's agent name.
    Info {
        pane: String,
        /// Print `{pane, kind, fields: [{label, value, hint}]}` instead of one line per field.
        #[arg(long)]
        json: bool,
    },
    /// What a plugin pane shows, as data: every feed it renders from, with its params and
    /// value, as one JSON object. Use it instead of `pane shot` to read a plugin pane. No
    /// client has to be attached.
    Data {
        pane: String,
        /// Print only the feeds with this name, such as `work.prs`.
        #[arg(long)]
        feed: Option<String>,
    },
    /// Change what a pane shows: empty, terminal, settings, web (an artifact, given by --artifact),
    /// browser (a page, given by --page), plugin (a plugin's pane, given by --plugin and
    /// --plugin-pane) or files (a folder given by --dir, or one file given by --file).
    Kind {
        pane: String,
        #[arg(value_parser = wheel_proto::from_wire::<NewPaneKind>)]
        kind: NewPaneKind,
        /// The artifact a web pane shows, by name: one plain name, never a path.
        #[arg(long)]
        artifact: Option<String>,
        /// Which root the artifact is under: project or machine. With none, project if its wheel.toml
        /// has an entry by that name, else machine.
        #[arg(long, value_parser = wheel_proto::from_wire::<ArtifactScope>)]
        scope: Option<ArtifactScope>,
        /// The page a browser pane opens: an http or https URL, a file:/// URL, or about:blank. With
        /// none, the browser.homepage setting as it resolves for the pane's space. Named `page`
        /// rather than `url` because `--url` is this CLI's own flag for the daemon's address.
        #[arg(long)]
        page: Option<String>,
        /// The browser pane's home, the page its Mac and phone browsers open at. With none, the
        /// page (or the browser.homepage setting) is the home; given, `--page` is not read.
        #[arg(long)]
        home: Option<String>,
        /// The plugin a plugin pane shows, by id; see `wheel plugin ls`.
        #[arg(long, requires = "plugin_pane")]
        plugin: Option<String>,
        /// The id of the plugin's `[[pane]]` to show.
        #[arg(long, requires = "plugin")]
        plugin_pane: Option<String>,
        /// The folder a files pane shows as a tree beside a viewer, on the server's machine. A
        /// relative path is read against this directory.
        #[arg(long, conflicts_with = "file")]
        dir: Option<String>,
        /// The one file a files pane shows, with no tree, on the server's machine. A relative path
        /// is read against this directory.
        #[arg(long)]
        file: Option<String>,
        /// With `--dir`: the pane may change its folder from its path bar. Without it the folder is fixed.
        #[arg(long, requires = "dir")]
        browse: bool,
    },
    /// Start a pane again on what it is on: an agent restarts on the same conversation, a
    /// terminal's shell starts again in the directory it was in (resuming the agent it ran), a web
    /// pane reloads and runs its artifact's refresh, a browser reloads its page, a plugin pane runs
    /// its script again from the top. An empty pane is left as it is. An agent asked while a turn
    /// runs or messages wait queues the reload behind them and prints `<agent> turn <n>`: `wheel
    /// agent unsend`, `send-now` and `clear-queue` act on it as on a message.
    ///
    /// On an agent or terminal pane, `--env` and `--unset-env` change the environment the new
    /// process starts with, and the pane keeps the change. When an agent's home variable
    /// (CLAUDE_CONFIG_DIR, CODEX_HOME, PI_CODING_AGENT_DIR) changes, its conversation's file is
    /// copied to the same place in the new home first; one there with turns this one lacks
    /// refuses the reload, naming both files.
    Reload {
        pane: String,
        /// Start the new process with VAR set to VALUE, and keep it for the pane's later starts.
        /// Repeatable.
        #[arg(long = "env", value_name = "VAR=VALUE", value_parser = parse_env_pair)]
        env: Vec<(String, String)>,
        /// Drop a value --env kept, so the login shell decides VAR again. Repeatable.
        #[arg(long = "unset-env", value_name = "VAR")]
        unset_env: Vec<String>,
    },
    /// Print a browser pane's home, the page its Mac and phone browsers open at, or with a page
    /// set it. Setting it moves neither browser.
    Home {
        pane: String,
        /// Whatever the address field takes: a URL, `example.com`, a path, or about:blank.
        page: Option<String>,
    },
    /// Send one browser of a browser pane to a page, as typing it into its address field does;
    /// print the page the text named. The other browser stays where it is.
    Page {
        pane: String,
        /// Whatever the address field takes: a URL, `example.com`, a path, or about:blank.
        page: String,
        /// Which browser goes there: the Mac app's (default) or the phone's own web view. `phone`
        /// fails with "the phone is not attached" while the app is suspended.
        #[arg(long, value_parser = ["mac", "phone"], default_value = "mac")]
        on: String,
    },
    /// Say what the coding agent in a terminal pane is doing: needs_you, working or idle. The
    /// hooks Wheel's `claude` and `pi` wrappers add call this. Exits 0 and does nothing
    /// outside a Wheel pane, where `WHEEL_PANE` is unset.
    Report {
        #[arg(value_parser = wheel_proto::from_wire::<wheel_proto::ReportedStatus>)]
        status: wheel_proto::ReportedStatus,
        /// What a needs_you agent waits on, in words ("Bash: make test").
        #[arg(long, conflicts_with = "hook_input")]
        reason: Option<String>,
        /// Take the reason from Claude Code's hook input on stdin: a PermissionRequest's tool and
        /// what it acts on, or a Notification's message.
        #[arg(long)]
        hook_input: bool,
        /// The terminal pane; with none, the one this shell runs in.
        #[arg(long, env = "WHEEL_PANE")]
        pane: Option<String>,
    },
    /// Say how full the context window of the coding agent in a terminal pane is, in the agent's
    /// own figures. The extension Wheel's `pi` wrapper loads calls this. Exits 0 and does nothing
    /// outside a Wheel pane, where `WHEEL_PANE` is unset.
    ReportContext {
        /// Tokens in the conversation.
        #[arg(long)]
        used: u64,
        /// Tokens the window holds.
        #[arg(long)]
        size: u64,
        /// The terminal pane; with none, the one this shell runs in.
        #[arg(long, env = "WHEEL_PANE")]
        pane: Option<String>,
    },
    /// Say which conversation Claude Code in a terminal pane is in now: reads the `SessionStart`
    /// hook input on stdin (or takes `--conversation`) and tells the daemon its `session_id`. Added by
    /// Wheel's `claude` wrapper. Exits 0 and does nothing outside a Wheel pane.
    ReportConversation {
        /// The conversation id; with none, the `session_id` of the hook input on stdin.
        #[arg(long)]
        conversation: Option<String>,
        /// The terminal pane; with none, the one this shell runs in.
        #[arg(long, env = "WHEEL_PANE")]
        pane: Option<String>,
    },
    /// Claude Code's status-line command inside a Wheel pane: reads the status-line input on
    /// stdin, tells the daemon the context window it reports, then prints what the person's own
    /// status-line command prints for the same input. Added by Wheel's `claude` wrapper.
    Statusline {
        /// The terminal pane; with none, the one this shell runs in.
        #[arg(long, env = "WHEEL_PANE")]
        pane: Option<String>,
    },
    /// Wait for a web pane's artifact folder or data directory to change; print
    /// `pane_reload <pane> at <unix ms>`.
    WaitReload {
        pane: String,
        /// Seconds to wait (0 to 3600); exit 3 if no change arrives.
        #[arg(long, default_value_t = 10.0, value_parser = parse_timeout)]
        timeout: f64,
    },
    /// Print a browser pane's console messages since its last page load, one per line:
    /// `<UTC time> <level> <text>`, with `(<url>:<line>)` when the page said where. Uncaught
    /// errors and unhandled promise rejections are `error`. Exits 6 when the pane is not a
    /// browser pane or does not exist.
    Console {
        pane: String,
        /// Keep running and print each new message as it arrives.
        #[arg(long)]
        follow: bool,
        /// Print only messages written after this time, in unix milliseconds.
        #[arg(long)]
        since: Option<u64>,
        /// Print one JSON object per line: {time, level, text, url, line}.
        #[arg(long)]
        json: bool,
        /// Whose copy of the page: the Mac app's (default) or the one the phone draws itself.
        #[arg(long, value_parser = ["mac", "phone"])]
        on: Option<String>,
    },
    /// Write a PNG of what a pane shows to a file and print the absolute path written.
    ///
    /// The daemon asks a connected client that draws its panes (the Mac app) for the pane's own
    /// view, so no screen-recording permission and no window focus is needed. Any pane can be
    /// shot: in any space, in a window or not, popped out or in the tray. A pane no window draws
    /// is drawn alone in a window nobody sees (clear, past every screen's edge, never key), at the
    /// size it last had, once its web pages have loaded and drawn a frame, so nothing on screen
    /// changes. A web page is pictured as a visible page at its screen's pixel density, however its
    /// window is shown, so its animations run. Exits after the file is complete; fails when no
    /// client that draws panes is connected.
    ///
    /// With `--selector`, a browser pane's page is cropped to the first element the CSS selector
    /// matches; no match fails. With `--composite`, a browser pane's page is pictured from the
    /// layers the compositor draws on screen, without Screen Recording permission.
    Shot {
        pane: String,
        /// The PNG file to write; a relative path is taken from this shell's directory. With
        /// `--server`, an absolute path on that machine.
        out: PathBuf,
        /// Crop the picture to the first element this CSS selector matches (browser panes only).
        #[arg(long)]
        selector: Option<String>,
        /// Which client runs it: the Mac app (default) or the phone's own web view. `phone` fails
        /// with "the phone is not attached" while the app is suspended.
        #[arg(long, value_parser = ["mac", "phone"])]
        on: Option<String>,
        /// Capture the pane's whole scrollable content as one tall image, not the part in view:
        /// a web or artifact page at its full height, an agent chat's whole conversation.
        #[arg(long, conflicts_with = "selector")]
        full: bool,
        /// Picture a browser pane's page as the compositor draws it on screen (its layers at the
        /// scale they were drawn, so a layer scaled up shows blurred), not a fresh drawing of the page.
        #[arg(long, conflicts_with_all = ["selector", "full"])]
        composite: bool,
    },
    /// Draw a pane in wheeld itself, with no client, write the PNG to a file and print the path
    /// written, its size in device pixels and what drew it.
    ///
    /// Use this to look at any web, browser or plugin pane at any size: nothing needs to be
    /// attached and nothing on screen moves. wheeld opens the pane's page in the Chromium on its
    /// own machine (found on PATH, in Applications or in Playwright's cache, or named by
    /// WHEELD_BROWSER), with no window, WebGL and WebGPU drawn in software, dark colour scheme and
    /// a fresh profile with no logins. It waits for the picture to stop changing; `--wait` leaves a
    /// slow app longer. A browser pane is drawn at its home (`pane home`), not the page a client
    /// has moved to. The picture is Chromium's, so fonts and small details differ from the Mac
    /// app's WebKit; `pane shot` is what the person sees. A plugin pane a script draws is drawn by
    /// wheeld's own copy of the apps' drawing code.
    ///
    /// `--profile` picks the device: `phone` (390x844 at 3x, the status bar and home indicator
    /// left clear), `tablet` (768x1024 at 2x), `desktop` (1440x900 at 2x, the default) or `custom`
    /// (needs `--size`); `--size` and `--scale` replace the profile's. Page errors are printed on
    /// stderr as `note:` lines. Fails with "not renderable headlessly: <why>" for a terminal,
    /// agent, files, settings or empty pane (a mirror is drawn as its source), and "no renderer: <why>" on a machine with no
    /// Chromium.
    Render {
        pane: String,
        /// The PNG file to write; a relative path is taken from this shell's directory.
        out: PathBuf,
        /// The size in points, as `<width>x<height>`.
        #[arg(long, value_parser = parse_size)]
        size: Option<(f32, f32)>,
        /// Device pixels per point, 0.5 to 4.
        #[arg(long)]
        scale: Option<f32>,
        #[arg(long, value_parser = ["phone", "tablet", "desktop", "custom"])]
        profile: Option<String>,
        /// Seconds (0 to 60) a web page runs after it loads before its picture is taken.
        #[arg(long)]
        wait: Option<f32>,
    },
    /// Print the address of a pane's live feed and the file holding its token.
    ///
    /// `GET <address>/feed` streams JPEG pictures of the pane for as long as it is read, each
    /// labelled with the time, the pointer and the held keys; `POST <address>/input` sends it
    /// clicks and keys. Both take the token as `Authorization: Bearer`. The app that shows the
    /// pane sends the pictures, only while someone reads them: the Mac app, or with `--on phone`
    /// the iPhone app, which takes no input. This machine's wheeld only.
    Feed {
        /// The pane; left out with --app.
        #[arg(required_unless_present = "app", conflicts_with = "app")]
        pane: Option<String>,
        /// The app's whole window, watched only.
        #[arg(long)]
        app: bool,
        /// Whose copy of the pane: the Mac app's (default) or the iPhone's, which is watched
        /// only.
        #[arg(long, value_parser = ["mac", "phone"], conflicts_with = "app")]
        on: Option<String>,
    },
    /// Record a browser pane to an MP4 movie and print the absolute path, frames written and
    /// duration.
    ///
    /// The Mac app takes the page's own snapshots for `--seconds` and writes them as H.264, so no
    /// screen-recording permission and no window focus is needed. The picture
    /// is the page alone, without the pane's header. While it records, the page counts as visible
    /// at its screen's pixel density, whether or not a window shows it, so its animations run.
    /// The pane needs no window showing it (see `eval`). Fails when no client is connected, when
    /// the pane is not a browser pane, or when every frame came out one solid colour.
    Record {
        pane: String,
        /// The .mp4 file to write; a relative path is taken from this shell's directory. With
        /// `--server`, an absolute path on that machine.
        out: PathBuf,
        /// How long to record, 1 to 60.
        #[arg(long)]
        seconds: u64,
        /// Film the page as the compositor draws it on screen (its layers at the scale they were
        /// drawn), not the page's fresh snapshots.
        #[arg(long)]
        composite: bool,
        /// Which client runs it: the Mac app (default) or the phone's own web view. `phone` fails
        /// with "the phone is not attached" while the app is suspended.
        #[arg(long, value_parser = ["mac", "phone"])]
        on: Option<String>,
    },
    /// Run JavaScript in a browser pane's page (main frame) and print the result as JSON.
    ///
    /// The script is evaluated as an expression or statements; the value of the last expression is
    /// the result. A thrown error prints its message and exits non-zero. Fails when the pane is
    /// not a browser pane.
    ///
    /// No window has to show the pane, here or for `dom`, `record`, `observe`, `click`, `type`,
    /// `set`, `key`, `scroll`, `where` and `page`: the Mac app runs them in the page a window
    /// holds, and with none loads the pane's page at its home in a window nobody sees.
    Eval {
        pane: String,
        script: String,
        /// Which client runs it: the Mac app (default) or the phone's own web view. `phone` fails
        /// with "the phone is not attached" while the app is suspended.
        #[arg(long, value_parser = ["mac", "phone"])]
        on: Option<String>,
        /// Run it inside the frame of the page whose address starts with this, such as a game
        /// shown in an iframe from another origin, rather than in the page itself.
        #[arg(long)]
        frame: Option<String>,
    },
    /// List a browser pane's controls for an agent to drive, as one JSON object: `snapshot` (n),
    /// `width`, `height`, `elements` `[{id, role, label, frame, offscreen, checked, value}]` and the
    /// page's visible `text`. An id is `<snapshot>:<k>`; the act commands refuse one from an
    /// older snapshot with `stale_snapshot`. `--shot <path>` also writes the pane's PNG. Reads the
    /// main frame only; a cross-origin or nested iframe's controls are not listed. A plugin pane
    /// answers with the controls its view holds, in reading order: `revision`, `elements`
    /// `[{id, role, label, press, set, value or checked, disabled}]` and the view's `text`; a
    /// plugin control's id is its path in the view, the same while the control stays in it, and
    /// an id the view no longer holds is refused with `unknown_element`.
    Observe {
        pane: String,
        /// Also write the pane's picture to this absolute path.
        #[arg(long)]
        shot: Option<String>,
    },
    /// Click an element of the latest `observe`: the Mac's mouse events at the middle of its
    /// visible part, which the page sees as the person's click. Prints `{element, action, detail}`.
    /// On a plugin pane a click presses the control as its button would, or flips a CheckBox or
    /// Toggle, and prints `{element, action}`; a control with no press action is refused with
    /// `not_clickable`, a disabled one with `disabled`.
    Click {
        pane: String,
        /// An element id from the latest observe, `<snapshot>:<k>`.
        element: String,
    },
    /// Focus an element of the latest `observe` and type text into it, one key event per character.
    /// On a plugin pane the text is added to a TextField's value; any other control is refused
    /// with `not_typable`.
    Type {
        pane: String,
        element: String,
        text: String,
    },
    /// Focus an element of the latest `observe`, select what it holds and type text over it (an
    /// empty text clears it). On a plugin pane it writes the value of a control that holds one
    /// (a TextField's text, a Slider's or Stepper's number, a CheckBox's `true` or `false`, a
    /// picker's choice); a control that holds none is refused with `not_settable`.
    Set {
        pane: String,
        element: String,
        text: String,
    },
    /// Press a key in a browser pane: `Enter`, `Tab`, `Escape`, `Backspace`, `Delete`, `Up`, `Down`,
    /// `Left`, `Right`, `Home`, `End`, `PageUp`, `PageDown`, `Space` or one character, with `cmd+`,
    /// `ctrl+`, `alt+` or `shift+` in front. With `--element` the element takes focus first. A
    /// plugin pane takes no key: it is refused, and `click`, `set` and `type` act on its controls.
    Key {
        pane: String,
        key: String,
        #[arg(long)]
        element: Option<String>,
    },
    /// Scroll a browser pane's page, or with `--element` the nearest scrollable parent of an
    /// element of the latest `observe`, by `dx,dy` CSS pixels (positive scrolls right and down).
    /// A plugin pane scrolls its view by `dy` points.
    Scroll {
        pane: String,
        /// `dx,dy`, for example `0,600`.
        by: String,
        #[arg(long)]
        element: Option<String>,
    },
    /// Print a browser pane's document HTML, or the outer HTML of every element a CSS selector
    /// matches. No match fails with "no element matches <selector>".
    Dom {
        pane: String,
        /// A CSS selector; without one, the whole document.
        selector: Option<String>,
        /// Which client runs it: the Mac app (default) or the phone's own web view. `phone` fails
        /// with "the phone is not attached" while the app is suspended.
        #[arg(long, value_parser = ["mac", "phone"])]
        on: Option<String>,
    },
    /// Print the page a browser pane's browser is on now, as `<url><TAB><title>`.
    ///
    /// wheeld asks that one browser and waits 3 seconds. Fails with "the phone is not attached"
    /// while the phone's app is suspended, when no Mac app is connected, or when the pane is not
    /// a browser pane.
    Where {
        pane: String,
        /// Which browser: the Mac app (default) or the phone's own web view.
        #[arg(long, value_parser = ["mac", "phone"])]
        on: Option<String>,
    },
    /// Ask every client to show a pane. wheeld keeps no focused pane; each client shows its own.
    Focus { pane: String },
    /// Set the share of a split its first pane takes (0.1 to 0.9); the divider stays there as
    /// panes open and close, until `space equalize`.
    Ratio { split: String, ratio: f64 },
    /// Name a pane; the name is saved and every client shows it in place of the title its
    /// program set. With no name, clear it. An agent keeps its own pane's name current with
    /// `wheel pane rename "$WHEEL_PANE" "<what it is for>"`.
    Rename {
        pane: String,
        /// The name; omit it to clear the pane's name.
        name: Option<String>,
    },
    /// Pin a pane, or unpin it. A pinned web, browser or plugin pane keeps its page loaded in
    /// the Mac app while no window shows it, backgrounded included, so its audio plays on.
    Pin {
        pane: String,
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Turn a pane's own pushes (needs you, stopped, a long turn done) on or off. A quiet pane
    /// stays quiet through moves and kind changes; `wheel push send --pane` still sends.
    Push {
        pane: String,
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
}

#[derive(Subcommand)]
enum AgentCommand {
    /// Send an agent a message and print its reply as it streams.
    ///
    /// The target can also be a terminal pane running Claude Code, Codex or pi: the daemon pastes the
    /// message into its composer and submits it with the key that agent takes, queued behind a
    /// running turn, and the command returns once it is in; the reply shows in that pane. This is
    /// how one agent messages another. `wheel term send` is for raw keystrokes.
    ///
    /// When the turn ends for any reason but a normal finish, stderr gets one line with the raw
    /// protocol token, `[turn ended: max_tokens]`. The token is deliberate: scripts match on it,
    /// where the apps word the same reason for a person.
    Send {
        /// An agent pane's id, its agent name, or a terminal pane running a coding agent.
        agent: String,
        text: String,
        /// Seconds to wait for the reply to finish (0 to 3600).
        #[arg(long, default_value_t = 300.0, value_parser = parse_timeout)]
        timeout: f64,
        /// For an agent in a terminal pane: wait while the person has something half typed there,
        /// or the agent waits on them, and send once neither is so, however long that takes. A
        /// chat agent's composer is apart from its messages, so there it changes nothing.
        #[arg(long)]
        hold: bool,
    },
    /// Print an agent's conversation so far.
    Read {
        /// An agent pane's id or its agent name.
        agent: String,
        /// Print the agent's state and its raw events as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print the slash commands an agent accepts, one per line, as the agent reported them: the
    /// list a composer's picker offers. Fails while the agent has reported none.
    Commands {
        /// An agent pane's id or its agent name.
        agent: String,
        /// Print them as a JSON array of names.
        #[arg(long)]
        json: bool,
    },
    /// Stop an agent's running turn; messages queued behind it still run. Fails when no turn is
    /// running.
    Cancel {
        /// An agent pane's id or its agent name.
        agent: String,
    },
    /// Take back a message the agent has not answered: one still queued, or the running one before
    /// it produced any event. `agent send` prints the turn. Fails once the message is answered.
    Unsend {
        /// An agent pane's id or its agent name.
        agent: String,
        /// The message's turn id.
        turn: u64,
    },
    /// Run a queued message now: the running turn is interrupted and the message goes ahead of the
    /// rest of the queue. `agent send` prints the turn. Fails when the message is not queued.
    SendNow {
        /// An agent pane's id or its agent name.
        agent: String,
        /// The message's turn id.
        turn: u64,
    },
    /// Put a card in an agent's transcript: a pane or an artifact that a client draws live where
    /// the card sits in the conversation. An artifact name is looked for in the agent's space's
    /// project, then the machine's. Fails when the pane or artifact does not exist.
    #[command(group(clap::ArgGroup::new("card").required(true).args(["pane", "artifact"])))]
    Card {
        /// A pane's id, in any space.
        #[arg(long)]
        pane: Option<String>,
        /// An artifact's name.
        #[arg(long)]
        artifact: Option<String>,
        /// The agent whose transcript gets the card: an agent pane's id or its agent name; with
        /// none, the agent in this pane.
        #[arg(long, env = "WHEEL_PANE")]
        agent: Option<String>,
    },
    /// Set the steps of an agent's work, or move through them; the apps show them above the
    /// message box, with a spinner on the step in progress. Naming steps replaces the list and
    /// starts the first. With no step and no option it changes nothing. Prints the list. Fails
    /// when there is no list to move through.
    #[command(group(clap::ArgGroup::new("change").args(["steps", "next", "done", "clear"])))]
    Steps {
        /// The steps, in order, each a short phrase.
        #[arg(value_name = "STEP")]
        steps: Vec<String>,
        /// The step to start on, from 1; those before it are done.
        #[arg(long, value_name = "N", requires = "steps", conflicts_with_all = ["next", "done", "clear"])]
        at: Option<usize>,
        /// The step in progress is done; start the next one.
        #[arg(long)]
        next: bool,
        /// Every step is done.
        #[arg(long)]
        done: bool,
        /// Remove the list.
        #[arg(long)]
        clear: bool,
        /// The agent whose steps they are: an agent pane's id or its agent name; with none, the
        /// agent in this pane.
        #[arg(long, env = "WHEEL_PANE")]
        agent: Option<String>,
        /// Print a JSON array of `{content, status}`.
        #[arg(long)]
        json: bool,
    },
    /// Take back every queued message; the running turn is untouched. Fails when none is queued.
    ClearQueue {
        /// An agent pane's id or its agent name.
        agent: String,
    },
    /// Wait until an agent is ready (no turn running or queued) and print its pane, agent and
    /// state. Exits 3 when the time runs out first, 6 when the agent gave up. For a terminal pane
    /// running a coding agent, ready means its hooks last reported it idle.
    Wait {
        /// An agent pane's id, its agent name, or a terminal pane running a coding agent.
        agent: String,
        /// Seconds to wait (0 to 3600).
        #[arg(long, default_value_t = 60.0, value_parser = parse_timeout)]
        timeout: f64,
    },
    /// Print every agent pane as one JSON line, then the whole list again each time an agent's
    /// state or the layout changes and the list differs. Each row is `{space, cwd, pane, agent,
    /// harness, model, status}`, `status` being `idle`, `working`, `needs_you` or `stopped`. It
    /// ends when the daemon goes away.
    Watch,
    /// Print every agent event of this wheeld (or of `--server`'s) as one JSON line, as it
    /// happens: the JSON a `[[hook]]` reads (`event` is `turn_start`, `turn_end`, `fail`,
    /// `permission`, `answered`, `over_time` or `build_failed`, then `agent`, `pane`, `space`,
    /// `text`, `at_ms`, and `perm` and `request` for a permission). Needs no pane, runs until
    /// stopped, and ends with an error when the connection to wheeld is lost.
    Events {
        /// Follow the stream; wheeld keeps no past events, so this is the only mode.
        #[arg(long)]
        follow: bool,
    },
    /// Talk to an agent in voice mode until this command is stopped: take a voice lease of this
    /// command's own and name the agent, so wheeld runs a voice agent that speaks for it (ADR-0059). Prints the
    /// agent's name once it is set, then each sentence the voice agent says, after the
    /// milliseconds since the person's message of that turn was sent, and ends with an error when
    /// another connection takes that lease. Claude and Codex agents.
    Voice {
        /// An agent pane's id or its agent name.
        agent: String,
    },
    /// Print the conversations an agent holds for its directory, newest first, marking the one
    /// its pane is in.
    Conversations {
        /// An agent pane's id or its agent name.
        agent: String,
        /// Print them as JSON.
        #[arg(long)]
        json: bool,
        /// List at most this many.
        #[arg(long)]
        limit: Option<u32>,
        /// List only those after this one: its `updated_at`, as a listing prints it.
        #[arg(long)]
        before: Option<String>,
        /// Its id, which orders conversations with the same `updated_at`.
        #[arg(long)]
        before_id: Option<String>,
    },
    /// Print past conversation `id` of an agent's store as JSON, one transcript event per line,
    /// without loading it. Exits 1 when the store does not hold it. Only Claude Code's
    /// conversations can be read.
    History {
        /// An agent pane's id or its agent name.
        agent: String,
        id: String,
    },
    /// Put an agent's pane in a fresh conversation and print the agent's id for it. Every
    /// client's transcript empties with it.
    New {
        /// An agent pane's id or its agent name.
        agent: String,
    },
    /// Put an agent's pane back in a past conversation, named by an id `conversations` printed.
    /// Every client's transcript is replaced by that conversation's.
    Resume {
        /// An agent pane's id or its agent name.
        agent: String,
        id: String,
    },
    /// Fork an agent's conversation through its first `turns` turns into a new agent pane split
    /// right of the agent's own, and print the new pane and agent. A turn is one prompt and what
    /// the agent did after it. The agent's own conversation is untouched.
    Fork {
        /// An agent pane's id or its agent name.
        agent: String,
        /// How many turns, counted from the start of the conversation, the fork keeps.
        turns: u32,
    },
    /// Rewind an agent to the end of its first `turns` turns: it moves into a copy of its
    /// conversation cut there, the conversation it leaves stays in the harness's store, and the
    /// copy's id is printed. Fails while a turn runs or a message is queued.
    Rewind {
        /// An agent pane's id or its agent name.
        agent: String,
        /// How many turns, counted from the start of the conversation, the agent keeps.
        turns: u32,
    },
    /// Print how full an agent's context window is: tokens used out of the window and the percent,
    /// or `unknown` while the agent has reported none. With no agent, one line per agent pane.
    Context {
        /// An agent pane's id or its agent name.
        agent: Option<String>,
        /// Print the figures as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print the controls an agent offers, or set one by giving its id and a value.
    Config {
        /// An agent pane's id or its agent name.
        agent: String,
        config: Option<String>,
        value: Option<String>,
        /// Print the options as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum WorkCommand {
    /// Declare the items this pane works on, the step they are at and a one-line note. Replaces
    /// the pane's earlier declaration.
    Set {
        /// An item as `<kind>:<id>`, kind being bead, issue or pr (`bead:wheel-98u`, `pr:31`).
        #[arg(long = "item", value_parser = parse_work_item)]
        items: Vec<wheel_proto::WorkItem>,
        /// The step: plan, edit, build, verify, review or gate.
        #[arg(long, value_parser = wheel_proto::from_wire::<wheel_proto::WorkStage>)]
        stage: Option<wheel_proto::WorkStage>,
        /// What is happening now, one line.
        #[arg(long)]
        note: Option<String>,
        /// The pane; with none, the one this shell runs in.
        #[arg(long, env = "WHEEL_PANE")]
        pane: Option<String>,
    },
    /// Drop the pane's declaration: the work is done.
    Clear {
        /// The pane; with none, the one this shell runs in.
        #[arg(long, env = "WHEEL_PANE")]
        pane: Option<String>,
    },
}

/// `VAR=VALUE` for `--env`: the value may hold `=` and may be empty; the name may not.
fn parse_env_pair(text: &str) -> Result<(String, String), String> {
    match text.split_once('=') {
        Some((name, value)) if !name.is_empty() => Ok((name.to_string(), value.to_string())),
        _ => Err(format!("{text:?} is not VAR=VALUE")),
    }
}

fn parse_work_item(text: &str) -> Result<wheel_proto::WorkItem, String> {
    let (kind, id) = text
        .split_once(':')
        .ok_or_else(|| format!("{text} is not <kind>:<id>, e.g. bead:wheel-98u"))?;
    let kind = wheel_proto::from_wire::<wheel_proto::WorkKind>(kind)
        .map_err(|_| format!("{kind} is not one of bead, issue, pr"))?;
    if id.trim().is_empty() {
        return Err(format!("{text} has no id after the colon"));
    }
    Ok(wheel_proto::WorkItem {
        kind,
        id: id.trim().to_string(),
    })
}

#[derive(Subcommand)]
enum PermCommand {
    /// Print waiting permission requests as JSON.
    List,
    /// Answer one: `allow`, `deny`, or one of its option ids. The first argument is the request's
    /// id, or the id of the agent pane (or its agent) whose waiting request this answers.
    Answer {
        id: String,
        choice: String,
    },
    /// Wait for a permission request and print it as JSON (an already-waiting one counts).
    Wait {
        #[arg(long, default_value_t = 60.0, value_parser = parse_timeout)]
        timeout: f64,
    },
}

#[derive(Subcommand)]
enum TermCommand {
    /// Start a shell and print its id.
    Open {
        #[arg(long)]
        cwd: Option<String>,
        #[arg(long, default_value_t = 120)]
        cols: u16,
        #[arg(long, default_value_t = 32)]
        rows: u16,
    },
    /// Type text and press named keys in a terminal.
    Send {
        /// A terminal id, or the id of a pane showing a terminal.
        id: String,
        /// Text to type; may be empty when --key is given.
        #[arg(default_value = "")]
        text: String,
        /// Send the text as one bracketed paste, so a program that turned bracketed paste on
        /// reads its newlines as text rather than as Return.
        #[arg(long)]
        paste: bool,
        /// Press Return after the text.
        #[arg(long)]
        enter: bool,
        /// Press a named key after the text, in order (repeatable): enter, tab, esc, space,
        /// backspace, delete, up, down, left, right, home, end, pageup, pagedown, ctrl-a to ctrl-z,
        /// f1 to f12, or one character.
        #[arg(long = "key", value_parser = parse_key)]
        keys: Vec<Vec<u8>>,
    },
    /// Print a terminal's screen as the daemon holds it, then live output until --until appears or --timeout passes.
    Read {
        /// A terminal id, or the id of a pane showing a terminal.
        id: String,
        /// Stop when this text appears; exit 3 if it never does, 4 if the terminal exits first.
        #[arg(long)]
        until: Option<String>,
        /// Skip the screen: only output produced after this command attached counts.
        #[arg(long)]
        new: bool,
        /// Seconds to keep reading live output (0 to 3600).
        #[arg(long, default_value_t = 1.0, value_parser = parse_timeout)]
        timeout: f64,
    },
    /// End a terminal started with `term open`. A pane's terminal ends with its pane instead.
    Close { id: String },
}

/// Where `wheel install` puts the link: `dir`, else ~/.local/bin.
fn install_dir(dir: Option<PathBuf>) -> Result<PathBuf, Fail> {
    match dir {
        Some(dir) => Ok(std::path::absolute(dir).map_err(other)?),
        None => std::env::var("HOME")
            .map(|home| PathBuf::from(home).join(".local/bin"))
            .map_err(|_| Fail::Other("HOME is not set; pass --dir".into())),
    }
}

/// How the link in `dir` stands against this program: `installed`, `elsewhere`, `missing` or, when
/// it is there but `dir` is not on PATH, `not on PATH`.
fn install_state(dir: &std::path::Path, exe: &std::path::Path) -> &'static str {
    let link = dir.join("wheel");
    match std::fs::canonicalize(&link) {
        Err(_) => "missing",
        Ok(target) if target != exe => "elsewhere",
        Ok(_) => {
            let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
            let on_path = std::env::var_os("PATH").is_some_and(|path| {
                std::env::split_paths(&path).any(|p| std::fs::canonicalize(&p).unwrap_or(p) == dir)
            });
            if on_path {
                "installed"
            } else {
                "not on PATH"
            }
        }
    }
}

fn install(status: bool, dir: Option<PathBuf>) -> Result<(), Fail> {
    let dir = install_dir(dir)?;
    let exe = std::fs::canonicalize(std::env::current_exe().map_err(other)?).map_err(other)?;
    if !status {
        std::fs::create_dir_all(&dir).map_err(other)?;
        let link = dir.join("wheel");
        // A real file there is somebody's own `wheel`; only a link, which an earlier install made
        // or a rebuild left pointing elsewhere, is replaced.
        if std::fs::symlink_metadata(&link).is_ok_and(|m| !m.file_type().is_symlink()) {
            return Err(Fail::Other(format!(
                "{} exists and is not a link; remove it first",
                link.display()
            )));
        }
        // Replaced through a rename, so a running `wheel` never finds the path empty.
        let tmp = dir.join(".wheel.new");
        let _ = std::fs::remove_file(&tmp);
        std::os::unix::fs::symlink(&exe, &tmp).map_err(other)?;
        std::fs::rename(&tmp, &link).map_err(other)?;
    }
    println!(
        "{}: {} -> {}",
        install_state(&dir, &exe),
        dir.join("wheel").display(),
        exe.display()
    );
    Ok(())
}

/// The bytes a terminal receives when the named key is pressed.
fn parse_key(name: &str) -> Result<Vec<u8>, String> {
    wheel_proto::key_bytes(name).ok_or_else(|| format!("{name:?} is not a key name; see `wheel term send --help`"))
}

fn parse_timeout(s: &str) -> Result<f64, String> {
    let secs: f64 = s
        .parse()
        .map_err(|_| format!("{s:?} is not a number of seconds"))?;
    if (0.0..=3600.0).contains(&secs) {
        Ok(secs)
    } else {
        Err("timeout must be between 0 and 3600 seconds".into())
    }
}

/// A failure, carrying the exit code a script can branch on.
#[derive(Debug)]
enum Fail {
    Timeout(String),
    Exited(Option<u32>),
    Connect(String),
    Daemon(String),
    /// The socket closed or failed after connecting.
    Lost(String),
    /// A usage reading is stale or missing; the message says which and why.
    Usage(String),
    Other(String),
}

impl Fail {
    fn code(&self) -> u8 {
        match self {
            Fail::Other(_) => 1,
            Fail::Timeout(_) | Fail::Usage(_) => 3,
            Fail::Exited(_) => 4,
            Fail::Connect(_) => 5,
            Fail::Daemon(_) => 6,
            Fail::Lost(_) => 7,
        }
    }
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::Timeout(m) | Fail::Connect(m) | Fail::Other(m) | Fail::Usage(m) => f.write_str(m),
            Fail::Exited(code) => write!(
                f,
                "terminal exited (code {code:?}) before the text appeared"
            ),
            Fail::Daemon(m) => write!(f, "daemon: {m}"),
            Fail::Lost(m) => write!(f, "lost the connection to the daemon: {m}"),
        }
    }
}

fn other(e: impl std::fmt::Display) -> Fail {
    Fail::Other(e.to_string())
}

fn lost(e: impl std::fmt::Display) -> Fail {
    Fail::Lost(e.to_string())
}

use wheel_proto::fetch::Io;

type Ws = WebSocketStream<Box<dyn Io>>;

/// How long the daemon has to take a connection, read a request, or answer one it answers by itself.
const LINK_WAIT: Duration = Duration::from_secs(10);

/// The WebSocket handshake over `io`, as `request` names it; `shown` is its address for an error.
async fn handshake(
    shown: &str,
    request: tokio_tungstenite::tungstenite::handshake::client::Request,
    io: Box<dyn Io>,
) -> Result<Ws, Fail> {
    let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(wheel_proto::net::MAX_WS_MESSAGE))
        .max_frame_size(Some(wheel_proto::net::MAX_WS_MESSAGE));
    let (ws, _) = tokio_tungstenite::client_async_with_config(request, io, Some(config))
        .await
        .map_err(|e| match &e {
            tokio_tungstenite::tungstenite::Error::Http(reply) => match wheel_proto::hosts::refusal(reply.body().as_deref()) {
                Some(why) => Fail::Connect(format!("{shown} refused: {why}")),
                // Only a paired device is reached over wss.
                None if reply.status() == 401 && shown.starts_with("wss://") => Fail::Connect(format!(
                    "connect to {shown}: it no longer accepts this device; pair again with `wheel server add`"
                )),
                None => Fail::Connect(format!("connect to {shown}: {e}")),
            },
            _ => Fail::Connect(format!("connect to {shown}: {e}")),
        })?;
    Ok(ws)
}

/// The local wheeld's client token, from `token_file` or the default instance's support folder.
fn read_token(token_file: Option<PathBuf>) -> Result<String, Fail> {
    let path = match token_file {
        Some(path) => path,
        None => wheel_proto::support_dir(wheel_proto::DEFAULT_INSTANCE)
            .map(|dir| dir.join("token"))
            .map_err(|_| Fail::Connect("HOME is not set; pass --token-file".into()))?,
    };
    std::fs::read_to_string(&path)
        .map(|t| t.trim().to_string())
        .map_err(|e| Fail::Connect(format!("read token from {}: {e}", path.display())))
}

/// Open a WebSocket to `url` (its query included), over TLS pinning `pin` when given. A wheeld
/// too busy to take the connection would otherwise hold this command forever: the kernel
/// completes the TCP handshake whether or not wheeld ever reads, so the whole dial has a deadline.
/// How a connection is secured.
#[derive(Clone)]
enum Trust {
    /// The local listener: plain TCP.
    Local,
    /// A remote listener: TLS trusting only the certificate with this SHA-256.
    Pinned(String),
    /// A tailnet node: TLS with ordinary certificate checks.
    Public,
    /// An ssh forwarding's local end: plain bytes over this Unix socket.
    Socket(PathBuf),
}

async fn dial(url: &str, trust: &Trust) -> Result<Ws, Fail> {
    let open = async {
        let (shown, request, io) = transport(url, trust).await?;
        handshake(&shown, request, io).await
    };
    within_link_wait(url, open).await
}

/// `open`, or a timeout naming `url` without its query.
async fn within_link_wait<T>(
    url: &str,
    open: impl std::future::Future<Output = Result<T, Fail>>,
) -> Result<T, Fail> {
    let shown = url.split('?').next().unwrap_or(url);
    tokio::time::timeout(LINK_WAIT, open).await.map_err(|_| {
        Fail::Timeout(format!(
            "wheeld at {shown} took no connection within {}s",
            LINK_WAIT.as_secs()
        ))
    })?
}

/// The stream to the wheeld at `url`, with the address an error names and the request the URL
/// makes.
async fn transport(
    url: &str,
    trust: &Trust,
) -> Result<
    (
        String,
        tokio_tungstenite::tungstenite::handshake::client::Request,
        Box<dyn Io>,
    ),
    Fail,
> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    // Strip the query from what an error names: it carries the token.
    let shown = url.split('?').next().unwrap_or(url).to_string();
    let request = url
        .into_client_request()
        .map_err(|e| Fail::Connect(format!("{shown} is not a WebSocket URL: {e}")))?;
    let host = request
        .uri()
        .host()
        .unwrap_or_default()
        .trim_matches(['[', ']'])
        .to_string();
    let port = request
        .uri()
        .port_u16()
        .unwrap_or(if matches!(trust, Trust::Local) { 80 } else { 443 });
    if let Trust::Socket(socket) = trust {
        let stream = tokio::net::UnixStream::connect(socket)
            .await
            .map_err(|e| Fail::Connect(format!("connect to {shown}: {e}")))?;
        return Ok((shown, request, Box::new(stream)));
    }
    let tcp = match trust {
        Trust::Local => {
            let local = local_addresses(request.uri().scheme_str(), &host, port, &shown).await?;
            TcpStream::connect(&local[..]).await
        }
        _ => TcpStream::connect((host.as_str(), port)).await,
    }
    .map_err(|e| Fail::Connect(format!("connect to {shown}: {e}")))?;
    // Requests are small frames each answered before the next: Nagle would only hold them.
    let _ = tcp.set_nodelay(true);
    let config = match trust {
        Trust::Local | Trust::Socket(_) => None,
        Trust::Pinned(pin) => Some(wheel_proto::tls::pinned(pin).map_err(other)?),
        Trust::Public => Some(wheel_proto::tls::public().map_err(other)?),
    };
    let io: Box<dyn Io> = match config {
        None => Box::new(tcp),
        Some(config) => {
            let name = tokio_rustls::rustls::pki_types::ServerName::try_from(host.clone())
                .map_err(|e| Fail::Connect(format!("{shown}: {e}")))?;
            let tls = tokio_rustls::TlsConnector::from(std::sync::Arc::new(config))
                .connect(name, tcp)
                .await
                .map_err(|e| Fail::Connect(format!("connect to {shown}: {e}")))?;
            Box::new(tls)
        }
    };
    Ok((shown, request, io))
}

/// The addresses the local path may dial for `host`. It sends the token file's token over plain
/// TCP, so it reaches this machine only: every address is loopback and the scheme has no TLS.
async fn local_addresses(
    scheme: Option<&str>,
    host: &str,
    port: u16,
    shown: &str,
) -> Result<Vec<std::net::SocketAddr>, Fail> {
    let refuse = |why: &str| {
        Fail::Connect(format!(
            "{shown} {why}; --url reaches the wheeld on this machine only, and --server <label> reaches a paired one"
        ))
    };
    if !matches!(scheme, Some("ws" | "http")) {
        return Err(refuse("is not a ws:// address"));
    }
    let found: Vec<_> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| Fail::Connect(format!("connect to {shown}: {e}")))?
        .collect();
    if found.is_empty() || found.iter().any(|a| !a.ip().is_loopback()) {
        return Err(refuse("is not on this machine"));
    }
    Ok(found)
}

struct Conn {
    ws: Ws,
    next_req: u64,
    /// The URL dialed, its query included, and how it was secured: where `GET /file` goes.
    address: (String, Trust),
    /// Pushed events that arrived while waiting for a reply, delivered by the next `recv`.
    events: std::collections::VecDeque<ServerMsg>,
    /// What the running wheeld offers, once `require_compatible_server` read it: `send` refuses
    /// an op it did not list (ADR-0050).
    offer: Option<wheel_proto::Offer>,
    /// The ssh forwarding an `ssh://` address's connection runs through, ended with the connection.
    tunnel: Option<ssh::Tunnel>,
}

impl Conn {
    async fn open(url: &str, token_file: Option<PathBuf>) -> Result<Conn, Fail> {
        let token = read_token(token_file)?;
        Conn::dial(format!("{url}?token={token}"), Trust::Local).await
    }

    async fn dial(url: String, trust: Trust) -> Result<Conn, Fail> {
        let ws = dial(&url, &trust).await?;
        Ok(Conn::over(ws, (url, trust)))
    }

    fn over(ws: Ws, address: (String, Trust)) -> Conn {
        Conn {
            ws,
            address,
            next_req: 0,
            events: Default::default(),
            offer: None,
            tunnel: None,
        }
    }

    /// A connection to a paired server's remote listener at `url` presenting `query`
    /// (`token=<credential>`, or `pair=<token>` while pairing), over TLS that trusts only the
    /// certificate whose SHA-256 is `fingerprint`.
    async fn open_remote(url: &str, fingerprint: &str, query: &str) -> Result<Conn, Fail> {
        Conn::dial(format!("{url}?{query}"), Trust::Pinned(fingerprint.to_string())).await
    }

    /// A connection to the tailnet node at `url` presenting `query`.
    async fn open_tailnet(url: &str, query: &str) -> Result<Conn, Fail> {
        let socket = servers::Route::tailnet_socket(url)
            .ok_or_else(|| Fail::Connect(format!("{url} is not a tailnet address")))?;
        Conn::dial(format!("{socket}?{query}"), Trust::Public).await
    }

    fn req(&mut self) -> u64 {
        self.next_req += 1;
        self.next_req
    }

    async fn send(&mut self, msg: &ClientMsg) -> Result<(), Fail> {
        let text = serde_json::to_string(msg).map_err(other)?;
        if let Some(offer) = &self.offer {
            offer
                .admit(&text)
                .map_err(|refused| Fail::Daemon(format!("{refused} (Restart Server in the app)")))?;
        }
        tokio::time::timeout(LINK_WAIT, self.ws.send(Message::Text(text.into())))
            .await
            .map_err(|_| Fail::Timeout(format!("wheeld read nothing for {}s", LINK_WAIT.as_secs())))?
            .map_err(lost)
    }

    /// The next daemon message, or None if `wait` passes first.
    async fn recv(&mut self, wait: Duration) -> Result<Option<ServerMsg>, Fail> {
        match self.events.pop_front() {
            Some(event) => Ok(Some(event)),
            None => self.recv_frame(wait).await,
        }
    }

    /// Send a request and wait up to ten seconds for the reply carrying its `req` — enough for
    /// anything the daemon answers by itself.
    async fn call(&mut self, msg: ClientMsg, req: u64) -> Result<ServerMsg, Fail> {
        self.call_within(msg, req, Duration::from_secs(10)).await
    }

    /// The same, waiting `wait` in all for the reply carrying `req`: for a request the daemon
    /// cannot answer until a person has, such as a permission request.
    async fn call_within(
        &mut self,
        msg: ClientMsg,
        req: u64,
        wait: Duration,
    ) -> Result<ServerMsg, Fail> {
        self.send(&msg).await?;
        // One deadline for the reply: frames for other requests do not buy more time.
        let deadline = tokio::time::Instant::now() + wait;
        let mut held = std::collections::VecDeque::new();
        let result = loop {
            // Checked first: a socket with frames waiting answers at once, even at no time left.
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            let reply = match left.is_zero() {
                true => None,
                false => self.recv_frame(left).await?,
            };
            let Some(reply) = reply else {
                break Err(Fail::Timeout(format!(
                    "no reply from daemon within {:.0}s",
                    wait.as_secs_f64()
                )));
            };
            match &reply {
                ServerMsg::Error {
                    req: Some(r),
                    message,
                    ..
                } if *r == req => break Err(Fail::Daemon(message.clone())),
                _ if reply.req() == Some(req) => break Ok(reply),
                _ => held.push_back(reply),
            }
        };
        self.events.extend(held);
        result
    }

    /// The next frame off the socket, skipping the queue `recv` drains first.
    async fn recv_frame(&mut self, wait: Duration) -> Result<Option<ServerMsg>, Fail> {
        match self.recv_text(wait).await? {
            Some(text) => serde_json::from_str(&text).map(Some).map_err(other),
            None => Ok(None),
        }
    }

    /// The next text frame, undecoded.
    async fn recv_text(&mut self, wait: Duration) -> Result<Option<String>, Fail> {
        // Pings and other non-text frames do not restart the wait.
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if tokio::time::Instant::now() >= deadline {
                return Ok(None);
            }
            match tokio::time::timeout_at(deadline, self.ws.next()).await {
                Err(_) => return Ok(None),
                Ok(None) => return Err(lost("it closed the socket")),
                Ok(Some(frame)) => match frame.map_err(lost)? {
                    Message::Text(text) => return Ok(Some(text.to_string())),
                    Message::Close(Some(close)) => {
                        return Err(lost(format!("it closed the socket ({})", close.reason)))
                    }
                    _ => {}
                },
            }
        }
    }

    /// Refuse to go on when the running server is at another compatibility level than this
    /// command, whose replies this command could misread; otherwise keep its `ops`, so `send`
    /// refuses only an op the server lacks. The status reply is read as JSON, not as a
    /// `ServerMsg`, because a status from another level is one this command may not decode.
    async fn require_compatible_server(&mut self) -> Result<(), Fail> {
        // `hello` costs the daemon nothing; a wheeld older than it has only `status` to say what
        // it offers (ADR-0050: an older server still serves what it has).
        let offer = match self.offer_from(ClientMsg::Hello { req: None }).await? {
            Some(offer) => offer,
            None => self
                .offer_from(ClientMsg::Status { req: None })
                .await?
                .ok_or_else(|| Fail::Daemon("wheeld answered status with no offer".into()))?,
        };
        if let Err(mismatch) = offer.check() {
            let remedy = if mismatch.server_older() {
                "restart wheeld (Restart Server in the app)"
            } else {
                "install the Wheel that matches it"
            };
            return Err(Fail::Daemon(format!(
                "{}: {}; {remedy}",
                mismatch.headline(),
                mismatch.detail()
            )));
        }
        self.offer = Some(offer);
        Ok(())
    }

    /// Send `ask` (`hello` or `status`) under a new `req` and read the offer from its reply. None
    /// when this wheeld has no such op.
    async fn offer_from(&mut self, ask: ClientMsg) -> Result<Option<wheel_proto::Offer>, Fail> {
        let req = self.req();
        let ask = match ask {
            ClientMsg::Hello { .. } => ClientMsg::Hello { req: Some(req) },
            _ => ClientMsg::Status { req: Some(req) },
        };
        let is_hello = matches!(ask, ClientMsg::Hello { .. });
        let (text, value) = self.raw_reply(&ask, req).await?;
        if let Some(refused) = refusal(&value) {
            // `hello` failing means this wheeld has none, and `status` says what it offers.
            return match is_hello {
                true => Ok(None),
                false => Err(refused),
            };
        }
        wheel_proto::Offer::read(&text)
            .map(Some)
            .ok_or_else(|| Fail::Daemon(format!("wheeld answered {} with no offer", value["ev"])))
    }

    /// Send `msg` under `req` and return its reply undecoded, as text and as JSON, so a wheeld at
    /// any compatibility level can answer: its other frames, and a reply this build could not
    /// decode as a `ServerMsg`, never fail the read. An `error` reply is returned, not raised.
    async fn raw_reply(&mut self, msg: &ClientMsg, req: u64) -> Result<(String, serde_json::Value), Fail> {
        let op = serde_json::to_value(msg).ok().and_then(|v| v["op"].as_str().map(String::from)).unwrap_or_default();
        self.send(msg).await?;
        let deadline = tokio::time::Instant::now() + LINK_WAIT;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            let text = match left.is_zero() {
                true => None,
                false => self.recv_text(left).await?,
            };
            let Some(text) = text else {
                return Err(Fail::Timeout(format!("no reply from daemon within {}s", LINK_WAIT.as_secs())));
            };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            // A wheeld from before it named unsupported ops answers one with a "bad message" that
            // carries no `req`; one that does carries it.
            let unnamed_refusal = value["ev"] == "error"
                && value["req"].is_null()
                && value["message"].as_str().is_some_and(|m| m.contains(&format!("`{op}`")));
            if value["req"] == req || unnamed_refusal {
                return Ok((text, value));
            }
        }
    }

    /// Ask this machine's wheeld to re-execute itself (`staged: false`) or run its staged
    /// version (`staged: true`) at whatever compatibility level it is: a restart is how a wheeld
    /// behind this build's level reaches it, so it is never refused for the level it is moving off.
    async fn restart(&mut self, staged: bool) -> Result<(), Fail> {
        let req = self.req();
        let msg = match staged {
            false => ClientMsg::ServerReexec { req: Some(req) },
            true => ClientMsg::ServerUpdate { req: Some(req) },
        };
        let (_, value) = self.raw_reply(&msg, req).await?;
        refusal(&value).map_or(Ok(()), Err)
    }
}

/// The failure an `error` reply from `Conn::raw_reply` stands for; None for any other reply.
fn refusal(reply: &serde_json::Value) -> Option<Fail> {
    (reply["ev"] == "error").then(|| Fail::Daemon(reply["message"].as_str().unwrap_or("error").to_string()))
}

/// `wheel pane feed`: the pane's feed address on this machine's wheeld and its token file.
async fn feed_address(url: &str, server: Option<&str>, token_file: Option<PathBuf>, pane: Option<&str>, phone: bool) -> Result<(), Fail> {
    if server.is_some_and(|s| !servers::is_local(s)) {
        return Err(Fail::Other("run `wheel pane feed` on the pane's own machine".into()));
    }
    let token_file = match token_file {
        Some(path) => path,
        None => wheel_proto::support_dir(wheel_proto::DEFAULT_INSTANCE)
            .map(|dir| dir.join("token"))
            .map_err(|_| Fail::Connect("HOME is not set; pass --token-file".into()))?,
    };
    if let Some(pane) = pane {
        let mut conn = Conn::open(url, Some(token_file.clone())).await?;
        let req = conn.req();
        conn.call(ClientMsg::PaneInfo { req: Some(req), pane: pane.to_string() }, req).await?;
    }
    let pane = pane.unwrap_or("app");
    let base = url.replacen("ws://", "http://", 1);
    let base = base.strip_suffix("/ws").unwrap_or(&base);
    let side = if phone { "/phone" } else { "" };
    println!("{base}/feed/{pane}{side}\n{}", token_file.display());
    Ok(())
}

/// Whether `command` needs a wheeld at this build's compatibility level. `status` is how a person
/// finds out what the server is, the reports are hooks that decode only an acknowledgement, and
/// `restart` is how a wheeld at another level gets to this one.
fn checks_level(command: &Command) -> bool {
    !matches!(
        command,
        Command::Status { .. }
            | Command::Restart { .. }
            | Command::Pane(
                PaneCommand::Report { .. }
                    | PaneCommand::ReportContext { .. }
                    | PaneCommand::ReportConversation { .. }
            )
    )
}

/// Add `site` (grid, popped or backgrounded) to every pane of a listing of spaces, so a reader
/// need not know that `root`, `popped` and `backgrounded` are the three places.
fn mark_sites(spaces: &mut serde_json::Value) {
    fn mark(node: &mut serde_json::Value, site: &str, frames: &serde_json::Value) {
        if node["node"] == "pane" {
            node["site"] = site.into();
            let frame = node["id"].as_str().and_then(|id| frames.get(id)).cloned();
            if let (true, Some(frame)) = (site == "popped", frame) {
                node["frame"] = frame;
            }
        }
        for child in ["a", "b"] {
            if node.get(child).is_some() {
                mark(&mut node[child], site, frames);
            }
        }
    }
    let Some(spaces) = spaces.as_array_mut() else {
        return;
    };
    for space in spaces {
        let frames = space["frames"].clone();
        if let Some(root) = space.get_mut("root") {
            mark(root, "grid", &frames);
        }
        for (key, site) in [("popped", "popped"), ("backgrounded", "backgrounded")] {
            if let Some(trees) = space.get_mut(key).and_then(|t| t.as_array_mut()) {
                for tree in trees {
                    mark(tree, site, &frames);
                }
            }
        }
    }
}

/// `wheel status` prints the reply as wheeld sent it: a status from another compatibility level
/// is one this build may not decode, and reading its `compat` is how a deploy finds that level.
async fn status(conn: &mut Conn) -> Result<(), Fail> {
    let req = conn.req();
    let (_, mut reply) = conn.raw_reply(&ClientMsg::Status { req: Some(req) }, req).await?;
    if let Some(refused) = refusal(&reply) {
        return Err(refused);
    }
    if let Some(spaces) = reply.get_mut("spaces") {
        mark_sites(spaces);
    }
    println!("{}", serde_json::to_string_pretty(&reply).map_err(other)?);
    Ok(())
}

/// `wheel stream`: list, start, stop and tail merged streams.
async fn stream(conn: &mut Conn, command: StreamCommand) -> Result<(), Fail> {
    match command {
        StreamCommand::Ls { space, json } => {
            let space = default_space(conn, space).await?;
            let req = conn.req();
            let ServerMsg::Streams { groups, .. } = conn
                .call(ClientMsg::StreamLs { req: Some(req), space }, req)
                .await?
            else {
                return Err(Fail::Other("unexpected reply to stream ls".into()));
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&groups).map_err(other)?);
                return Ok(());
            }
            for g in &groups {
                let state = if g.running { "running" } else { "stopped" };
                println!("{} ({state})", g.group);
                for s in &g.sources {
                    let tz = s.tz.as_deref().map(|z| format!(" tz={z}")).unwrap_or_default();
                    println!("  {} [{}]{tz}\t{}", s.name, s.kind, s.command);
                    if let Some(problem) = &s.problem {
                        println!("    problem: {problem}");
                    }
                }
                if let Some(file) = &g.file {
                    println!("  file: {file}");
                }
            }
            Ok(())
        }
        StreamCommand::Start { group, space } => {
            let space = default_space(conn, space).await?;
            let req = conn.req();
            let ServerMsg::StreamStarted { stream, .. } = conn
                .call(ClientMsg::StreamStart { req: Some(req), group, space }, req)
                .await?
            else {
                return Err(Fail::Other("unexpected reply to stream start".into()));
            };
            println!("{}", stream.file);
            Ok(())
        }
        StreamCommand::Stop { group, space } => {
            let space = default_space(conn, space).await?;
            simple(conn, |req| ClientMsg::StreamStop { req: Some(req), group, space }).await
        }
        StreamCommand::Tail { group, since, follow, json, space } => {
            let space = default_space(conn, space).await?;
            let req = conn.req();
            conn.send(&ClientMsg::StreamTail {
                req: Some(req),
                group,
                space,
                since_ms: since,
                follow,
            })
            .await?;
            let show = |lines: &[wheel_proto::StreamLine]| {
                for line in lines {
                    if json {
                        println!("{}", line.json());
                    } else {
                        println!("{}", line.plain());
                    }
                }
            };
            loop {
                // A followed stream can be quiet for as long as its sources are.
                let Some(msg) = conn.recv(Duration::from_secs(3600)).await? else {
                    continue;
                };
                match msg {
                    ServerMsg::StreamLines { req: r, lines, ended } if r == req => {
                        show(&lines);
                        if ended {
                            return Ok(());
                        }
                    }
                    ServerMsg::Error { req: Some(r), message, .. } if r == req => {
                        return Err(Fail::Daemon(message));
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Where the server list lives, and the list.
fn server_list() -> Result<(PathBuf, Vec<servers::Server>), Fail> {
    let path = servers::path().map_err(Fail::Other)?;
    let list = servers::load(&path).map_err(Fail::Other)?;
    Ok((path, list))
}

/// The listed server `selector` names, by label or id.
fn server_named<'a>(list: &'a [servers::Server], selector: &str) -> Result<&'a servers::Server, Fail> {
    servers::find(list, selector).ok_or_else(|| {
        Fail::Other(format!(
            "no server {selector}; `wheel server list` names the paired ones"
        ))
    })
}

/// A connection to a saved server through the first of its addresses that answers, from the one
/// that answered last (ADR-0062), and that address. An address that now leads to another wheeld
/// counts as one that did not answer.
async fn open_server(
    list: &std::path::Path,
    server: &servers::Server,
) -> Result<(Conn, String), Fail> {
    let mut failed = Vec::new();
    for address in server.order() {
        let opened = match address.route {
            servers::Route::Https => match servers::credential_get(list, &server.id) {
                Ok(credential) => {
                    Conn::open_remote(&address.url, &address.fingerprint, &format!("token={credential}"))
                        .await
                }
                Err(why) => Err(Fail::Connect(why)),
            },
            servers::Route::Ssh => ssh::open(&address.url).await.map(|(conn, _)| conn),
            servers::Route::Tailnet => {
                match servers::credential_get(list, &servers::Route::tailnet_credential(&server.id)) {
                    Ok(credential) => Conn::open_tailnet(&address.url, &format!("token={credential}")).await,
                    Err(why) => Err(Fail::Connect(why)),
                }
            }
        };
        let mut conn = match opened {
            Ok(conn) => conn,
            Err(fail) => {
                failed.push(format!("{}: {fail}", address.url));
                continue;
            }
        };
        let found = server_id(&mut conn).await?;
        if found != server.id {
            failed.push(format!(
                "{} now leads to another wheeld: {} paired with {}, this one is {}; pair again with `wheel server add`",
                address.url,
                server.label,
                server.id,
                if found.is_empty() { "a wheeld that reports no id" } else { &found }
            ));
            continue;
        }
        if let Err(why) = servers::answered(list, &server.id, &address.url) {
            eprintln!("wheel: keeping which address answered for {}: {why}", server.label);
        }
        return Ok((conn, address.url.clone()));
    }
    Err(Fail::Connect(match failed.is_empty() {
        true => format!(
            "{} has no address this wheel can dial yet: {}",
            server.label,
            addresses_of(server)
        ),
        false => failed.join("; "),
    }))
}

/// A server's addresses, comma-separated.
fn addresses_of(server: &servers::Server) -> String {
    server.addresses.iter().map(|a| a.url.as_str()).collect::<Vec<_>>().join(", ")
}

/// The `host.id` the wheeld on `conn` reports; empty from one older than ids.
async fn server_id(conn: &mut Conn) -> Result<String, Fail> {
    let req = conn.req();
    match conn.call(ClientMsg::RemoteInfo { req: Some(req) }, req).await? {
        ServerMsg::Remote { server, .. } => Ok(server),
        _ => Err(Fail::Other("unexpected reply to remote_info".into())),
    }
}

/// This machine's name, for the device name a server lists this `wheel` under.
fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is writable for its whole length, and gethostname writes at most that.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    match rc {
        0 => String::from_utf8_lossy(&buf[..end]).into_owned(),
        _ => String::new(),
    }
}

/// `wheel server`: the paired-server list, edited and checked without the local wheeld.
async fn server_command(
    command: ServerCommand,
    url: &str,
    token_file: Option<PathBuf>,
) -> Result<(), Fail> {
    let (path, mut list) = server_list()?;
    match command {
        ServerCommand::List { json } => {
            if json {
                let value = serde_json::json!({ "local": true, "servers": list });
                println!("{}", serde_json::to_string_pretty(&value).map_err(other)?);
                return Ok(());
            }
            println!("{:<16} {:<36} {:<8} ADDRESSES", "LABEL", "ID", "ENABLED");
            println!("{:<16} {:<36} {:<8} this machine", servers::LOCAL, "-", "yes");
            for s in &list {
                let on = if s.enabled { "yes" } else { "no" };
                println!("{:<16} {:<36} {:<8} {}", s.label, s.id, on, addresses_of(s));
            }
            Ok(())
        }
        ServerCommand::Status { json } => {
            server_status(&path, &list, url, token_file, json).await
        }
        ServerCommand::Add { code, label } if code.starts_with("ssh://") => {
            server_add_ssh(&path, &mut list, code, label).await
        }
        ServerCommand::Add { code, label } if servers::Route::of(&code) == Some(servers::Route::Tailnet) => {
            server_add_tailnet(&path, &mut list, code, label).await
        }
        ServerCommand::Add { code, label } => server_add(&path, &mut list, code, label).await,
        ServerCommand::Rename { server, label } => {
            let id = server_named(&list, &server)?.id.clone();
            servers::check_label(&list, &label, &id).map_err(Fail::Other)?;
            let entry = list.iter_mut().find(|s| s.id == id).expect("found above");
            let old = std::mem::replace(&mut entry.label, label.clone());
            servers::save(&path, &list).map_err(Fail::Other)?;
            println!("renamed {old} to {label} ({id})");
            Ok(())
        }
        ServerCommand::Remove { server } => {
            let gone = server_named(&list, &server)?.clone();
            servers::credential_delete(&path, &gone.id).map_err(Fail::Other)?;
            servers::credential_delete(&path, &servers::Route::tailnet_credential(&gone.id)).map_err(Fail::Other)?;
            list.retain(|s| s.id != gone.id);
            servers::save(&path, &list).map_err(Fail::Other)?;
            println!("removed {} ({})", gone.label, gone.id);
            if let Some(device) = gone.device() {
                println!(
                    "it still lists this device as {device}: run `wheel remote revoke {device}` on it to end the credential"
                );
            }
            Ok(())
        }
        ServerCommand::App(command) => app_server(&list, command),
        ServerCommand::Enable { server } => server_enable(&path, &mut list, &server, true),
        ServerCommand::Disable { server } => server_enable(&path, &mut list, &server, false),
    }
}

/// `wheel server app`: the Mac app's list, edited from this `wheel`'s (`list`).
fn app_server(list: &[servers::Server], command: AppServerCommand) -> Result<(), Fail> {
    let path = servers::app_path().map_err(Fail::Other)?;
    let mut app = servers::app_load(&path).map_err(Fail::Other)?;
    match command {
        AppServerCommand::List { json } => {
            if json {
                println!("{}", serde_json::to_string_pretty(&app).map_err(other)?);
                return Ok(());
            }
            println!("{:<16} {:<36} {:<8} ADDRESSES", "LABEL", "ID", "ENABLED");
            for s in &app {
                let on = if s.enabled { "yes" } else { "no" };
                println!("{:<16} {:<36} {:<8} {}", s.label, s.id, on, addresses_of(s));
            }
            Ok(())
        }
        AppServerCommand::Add { server } => {
            let held = server_named(list, &server)?;
            let entry = servers::for_app(held).ok_or_else(|| {
                Fail::Other(format!(
                    "{} has no ssh:// or tailnet address for the app; `wheel server add ssh://you@host` gives it one",
                    held.label
                ))
            })?;
            let verb = if app.iter().any(|s| s.id == entry.id) { "updated" } else { "added" };
            app.retain(|s| s.id != entry.id);
            println!("{verb} {} ({}) in the Mac app: {}", entry.label, entry.id, addresses_of(&entry));
            app.push(entry);
            servers::app_save(&path, &app).map_err(Fail::Other)
        }
        AppServerCommand::Remove { server } => {
            let gone = servers::find(&app, &server)
                .ok_or_else(|| Fail::Other(format!("the Mac app lists no server {server}; `wheel server app list` names them")))?
                .clone();
            app.retain(|s| s.id != gone.id);
            servers::app_save(&path, &app).map_err(Fail::Other)?;
            println!("removed {} ({}) from the Mac app", gone.label, gone.id);
            Ok(())
        }
    }
}

/// Turn a server on or off for `--server` and `status`.
fn server_enable(
    path: &std::path::Path,
    list: &mut [servers::Server],
    selector: &str,
    enabled: bool,
) -> Result<(), Fail> {
    let id = server_named(list, selector)?.id.clone();
    let entry = list.iter_mut().find(|s| s.id == id).expect("found above");
    entry.enabled = enabled;
    let label = entry.label.clone();
    servers::save(path, list).map_err(Fail::Other)?;
    println!("{} {label}", if enabled { "enabled" } else { "disabled" });
    Ok(())
}

/// The pairing code `wheel remote pair` prints.
#[derive(serde::Deserialize)]
struct PairingCode {
    url: String,
    token: String,
    cert_sha256: String,
}

/// Pair with the server whose code is `code` and list it, or refresh it when it is listed.
async fn server_add(
    path: &std::path::Path,
    list: &mut Vec<servers::Server>,
    code: String,
    label: Option<String>,
) -> Result<(), Fail> {
    let code = match code.as_str() {
        "-" => {
            use std::io::Read as _;
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text).map_err(other)?;
            text
        }
        _ => code,
    };
    let code: PairingCode = serde_json::from_str(code.trim())
        .map_err(|e| Fail::Other(format!("that is not a pairing code: {e}")))?;
    if !code.url.starts_with("wss://") {
        return Err(Fail::Other("the pairing code's address must start with wss://".into()));
    }
    if code.cert_sha256.len() != 64 || !code.cert_sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(Fail::Other(
            "the pairing code's certificate fingerprint is not 64 hex digits".into(),
        ));
    }
    let fingerprint = code.cert_sha256.to_ascii_lowercase();
    // A label that can never be taken is refused before the code is spent.
    if let Some(label) = &label {
        servers::check_label(&[], label, "").map_err(Fail::Other)?;
    }
    let query = format!("pair={}&name={}", escape(&code.token), escape(&device_name()));
    let conn = Conn::open_remote(&code.url, &fingerprint, &query).await?;
    let address = servers::Address {
        route: servers::Route::Https,
        url: code.url.clone(),
        fingerprint,
        device: String::new(),
    };
    keep_paired(path, list, conn, label, address).await
}

/// Pair with the wheeld at a tailnet address, which asks for no code: Tailscale says who this is.
async fn server_add_tailnet(
    path: &std::path::Path,
    list: &mut Vec<servers::Server>,
    url: String,
    label: Option<String>,
) -> Result<(), Fail> {
    if let Some(label) = &label {
        servers::check_label(&[], label, "").map_err(Fail::Other)?;
    }
    let conn = Conn::open_tailnet(&url, &format!("pair=&name={}", escape(&device_name()))).await?;
    let address = servers::Address {
        route: servers::Route::Tailnet,
        url,
        fingerprint: String::new(),
        device: String::new(),
    };
    keep_paired(path, list, conn, label, address).await
}

fn device_name() -> String {
    format!("wheel CLI on {}", hostname())
}

/// Take the credential a pairing connection is sent and list its server under `address`, or
/// refresh it when it is listed.
async fn keep_paired(
    path: &std::path::Path,
    list: &mut Vec<servers::Server>,
    mut conn: Conn,
    label: Option<String>,
    mut address: servers::Address,
) -> Result<(), Fail> {
    // The server spends the token and sends the credential as the connection's first frame.
    let (device, credential, id) = loop {
        match conn.recv(LINK_WAIT).await? {
            Some(ServerMsg::Paired {
                device,
                credential,
                server,
            }) => break (device, credential, server),
            Some(_) => {}
            None => return Err(Fail::Timeout("the server sent no credential".into())),
        }
    };
    // A code is spent now: from here a failure leaves its device on the server, so says which.
    // A tailnet client that adds again gets the same device, and revoking it would lock this
    // machine out.
    let route = address.route;
    let orphan = |why: String| {
        Fail::Other(match route {
            servers::Route::Tailnet => format!("{why}; add the address again"),
            _ => format!(
                "{why}; pair again (the server drops the unused device {device} within 5 minutes)"
            ),
        })
    };
    if id.is_empty() {
        return Err(orphan(format!(
            "the wheeld at {} reports no id, so it cannot be told apart from another; restart it to update, then pair again",
            address.url
        )));
    }
    servers::check_id(&id).map_err(orphan)?;
    let req = conn.req();
    let host = match conn.call(ClientMsg::Status { req: Some(req) }, req).await {
        Ok(ServerMsg::Status { host, .. }) => host,
        Ok(_) => return Err(orphan("unexpected reply to status".into())),
        Err(fail) => return Err(orphan(fail.to_string())),
    };
    let listed = list.iter().position(|s| s.id == id);
    let label = label_for(list, label, listed, &host.name, &id);
    servers::check_label(list, &label, &id).map_err(orphan)?;
    let key = match address.route {
        servers::Route::Tailnet => servers::Route::tailnet_credential(&id),
        _ => id.clone(),
    };
    servers::credential_set(path, &key, &credential).map_err(orphan)?;
    address.device = device.clone();
    let url = address.url.clone();
    let (route, fingerprint) = (address.route, address.fingerprint.clone());
    let before = list.clone();
    match listed {
        // Paired again: its other addresses stay, and this one is replaced or added.
        Some(at) => {
            let held = &mut list[at];
            held.label = label.clone();
            held.pair_again(address);
            held.enabled = true;
        }
        None => list.push(servers::Server {
            label: label.clone(),
            id: id.clone(),
            addresses: vec![address],
            answered: Some(url.clone()),
            enabled: true,
        }),
    }
    if let Err(why) = servers::save(path, list) {
        // The credential would sit in the Keychain with no entry naming it; a re-pair kept its old one.
        if listed.is_none() {
            let _ = servers::credential_delete(path, &key);
        }
        *list = before;
        return Err(orphan(why));
    }
    // wheeld keeps the device only once it presents its credential, which this command may never
    // do again. The server's own next connection presents it too, so a failure is only told.
    let query = format!("token={credential}");
    let presented = match route {
        servers::Route::Tailnet => Conn::open_tailnet(&url, &query).await,
        _ => Conn::open_remote(&url, &fingerprint, &query).await,
    };
    if let Err(why) = presented {
        eprintln!("wheel: {why}; {label} keeps this device only if a `wheel --server {label}` command reaches it within 5 minutes");
    }
    let verb = if listed.is_some() { "paired again with" } else { "paired with" };
    println!("{verb} {label} ({id}), named {}", host.name);
    Ok(())
}

/// The label a server is added under: the one asked for, else the one it is listed under, else
/// its name's, else its id's first part; `-2`, `-3`... when another server has it.
fn label_for(
    list: &[servers::Server],
    asked: Option<String>,
    listed: Option<usize>,
    name: &str,
    id: &str,
) -> String {
    match (asked, listed) {
        (Some(label), _) => label,
        (None, Some(at)) => list[at].label.clone(),
        (None, None) => {
            let base = match servers::label_of(name) {
                l if l.is_empty() || l == servers::LOCAL => {
                    format!("server-{}", id.split('-').next().unwrap_or(id))
                }
                l => l,
            };
            (1..)
                .map(|n| match n {
                    1 => base.clone(),
                    n => format!("{base}-{n}"),
                })
                .find(|l| servers::check_label(list, l, id).is_ok())
                .expect("some suffix is free")
        }
    }
}

/// Add the wheeld at an `ssh://` address, reached with this machine's ssh, or give the server
/// already listed under its id that address. Nothing is kept for it: ssh authenticates each time.
async fn server_add_ssh(
    path: &std::path::Path,
    list: &mut Vec<servers::Server>,
    url: String,
    label: Option<String>,
) -> Result<(), Fail> {
    if let Some(label) = &label {
        servers::check_label(&[], label, "").map_err(Fail::Other)?;
    }
    let (mut conn, report) = ssh::open(&url).await?;
    let id = server_id(&mut conn).await?;
    servers::check_id(&id).map_err(Fail::Other)?;
    let listed = list.iter().position(|s| s.id == id);
    let label = label_for(list, label, listed, &report.name, &id);
    servers::check_label(list, &label, &id).map_err(Fail::Other)?;
    let address = servers::Address {
        route: servers::Route::Ssh,
        url: url.clone(),
        fingerprint: String::new(),
        device: String::new(),
    };
    match listed {
        Some(at) => {
            let held = &mut list[at];
            held.label = label.clone();
            held.add_address(address);
            held.answered = Some(url.clone());
        }
        None => list.push(servers::Server {
            id: id.clone(),
            label: label.clone(),
            addresses: vec![address],
            answered: Some(url.clone()),
            enabled: true,
        }),
    }
    servers::save(path, list).map_err(Fail::Other)?;
    let verb = if listed.is_some() { "gave" } else { "added" };
    println!("{verb} {label} ({id}) the address {url}, named {}", report.name);
    Ok(())
}

/// One server's answer to `wheel server status`.
#[derive(serde::Serialize)]
struct ServerState {
    label: String,
    id: String,
    /// The address that answered; every address when none did.
    url: String,
    enabled: bool,
    /// `ok`, `disabled`, or why it did not answer as the wheeld it paired with.
    state: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    platform: String,
}

/// Connect to the local wheeld and every enabled server at once and report each.
async fn server_status(
    path: &std::path::Path,
    list: &[servers::Server],
    local_url: &str,
    token_file: Option<PathBuf>,
    json: bool,
) -> Result<(), Fail> {
    async fn host_of(conn: &mut Conn) -> Result<wheel_proto::HostAccess, Fail> {
        let req = conn.req();
        match conn.call(ClientMsg::Status { req: Some(req) }, req).await? {
            ServerMsg::Status { host, .. } => Ok(*host),
            _ => Err(Fail::Other("unexpected reply to status".into())),
        }
    }
    let local = async {
        let host = async { host_of(&mut Conn::open(local_url, token_file).await?).await }.await;
        (local_url.to_string(), host)
    };
    let remote = list.iter().map(|server| async move {
        if !server.enabled {
            return None;
        }
        Some(
            async {
                let (mut conn, address) = open_server(path, server).await?;
                Ok::<_, Fail>((host_of(&mut conn).await?, address))
            }
            .await,
        )
    });
    let ((local_url, local), remote) =
        tokio::join!(local, futures_util::future::join_all(remote));
    let state_of = |host: &Option<Result<wheel_proto::HostAccess, Fail>>| match host {
        None => ("disabled".to_string(), String::new(), String::new()),
        Some(Ok(h)) => ("ok".to_string(), h.name.clone(), h.platform.clone()),
        Some(Err(fail)) => (fail.to_string(), String::new(), String::new()),
    };
    let mut rows = Vec::new();
    let local = Some(local);
    let (state, name, platform) = state_of(&local);
    rows.push(ServerState {
        label: servers::LOCAL.into(),
        id: local.as_ref().and_then(|h| h.as_ref().ok()).map(|h| h.id.clone()).unwrap_or_default(),
        url: local_url,
        enabled: true,
        state,
        name,
        platform,
    });
    for (server, reached) in list.iter().zip(remote) {
        let (host, url) = match reached {
            Some(Ok((host, address))) => (Some(Ok(host)), address),
            Some(Err(fail)) => (Some(Err(fail)), addresses_of(server)),
            None => (None, addresses_of(server)),
        };
        let (state, name, platform) = state_of(&host);
        rows.push(ServerState {
            label: server.label.clone(),
            id: server.id.clone(),
            url,
            enabled: server.enabled,
            state,
            name,
            platform,
        });
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&rows).map_err(other)?);
    } else {
        for row in &rows {
            let what = match row.state.as_str() {
                "ok" => format!("ok: {} ({})", row.name, row.platform),
                other => other.to_string(),
            };
            println!("{:<16} {what}", row.label);
        }
    }
    let down: Vec<&str> = rows
        .iter()
        .filter(|r| r.state != "ok" && r.state != "disabled")
        .map(|r| r.label.as_str())
        .collect();
    match down.is_empty() {
        true => Ok(()),
        false => Err(Fail::Connect(format!("not answering: {}", down.join(", ")))),
    }
}

/// Print the daemon's remote listener as `key: value` lines, or say it is off.
async fn remote_info(conn: &mut Conn) -> Result<(), Fail> {
    let req = conn.req();
    let ServerMsg::Remote {
        listen,
        addresses,
        port,
        fingerprint,
        problem,
        server,
        tailnet,
        ..
    } = conn
        .call(ClientMsg::RemoteInfo { req: Some(req) }, req)
        .await?
    else {
        return Err(Fail::Other("unexpected reply to remote_info".into()));
    };
    if !server.is_empty() {
        println!("server: {server}");
    }
    let state = serde_json::to_value(tailnet.state).map_err(other)?;
    println!("tailnet: {}", state.as_str().unwrap_or_default());
    for (key, value) in [("tailnet url", &tailnet.url), ("tailnet login", &tailnet.login_url), ("tailnet problem", &tailnet.problem)] {
        if let Some(value) = value {
            println!("{key}: {value}");
        }
    }
    let Some(listen) = listen else {
        println!("remote access is off");
        return Ok(());
    };
    println!("listen: {listen}");
    if let Some(problem) = problem {
        return Err(Fail::Other(format!(
            "remote access did not start: {problem}"
        )));
    }
    println!("addresses: {}", addresses.join(", "));
    println!("port: {port}");
    println!("fingerprint: {fingerprint}");
    Ok(())
}

/// The pairing code for a new token: the JSON a phone reads, and with `qr` the QR it scans.
async fn remote_pair(conn: &mut Conn, address: Option<String>, qr: bool) -> Result<(), Fail> {
    let req = conn.req();
    let ServerMsg::Remote {
        listen,
        addresses,
        port,
        fingerprint,
        problem,
        ..
    } = conn
        .call(ClientMsg::RemoteInfo { req: Some(req) }, req)
        .await?
    else {
        return Err(Fail::Other("unexpected reply to remote_info".into()));
    };
    if listen.is_none() {
        return Err(Fail::Other("remote access is off".into()));
    }
    if let Some(problem) = problem {
        return Err(Fail::Other(format!(
            "remote access did not start: {problem}"
        )));
    }
    let address = wheel_proto::pairing::choose_address(&addresses, address.as_deref()).map_err(Fail::Other)?;
    let req = conn.req();
    let ServerMsg::Pairing { token, .. } = conn
        .call(ClientMsg::PairingIssue { req: Some(req) }, req)
        .await?
    else {
        return Err(Fail::Other("unexpected reply to pairing_issue".into()));
    };
    let code = wheel_proto::pairing::code(&fingerprint, &token, &address, port);
    println!("{code}");
    if qr {
        print!("{}", wheel_proto::pairing::qr(&code).map_err(Fail::Other)?);
    }
    Ok(())
}

async fn device_list(conn: &mut Conn) -> Result<Vec<wheel_proto::DeviceInfo>, Fail> {
    let req = conn.req();
    match conn.call(ClientMsg::DeviceList { req: Some(req) }, req).await? {
        ServerMsg::Devices { devices, .. } => Ok(devices),
        _ => Err(Fail::Other("unexpected reply to device_list".into())),
    }
}

async fn remote_devices(conn: &mut Conn, json: bool) -> Result<(), Fail> {
    let devices = device_list(conn).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&devices).map_err(other)?);
        return Ok(());
    }
    if devices.is_empty() {
        println!("no paired devices");
    }
    for d in devices {
        println!(
            "{}  {}  last seen {} ms  {}",
            d.id,
            d.name,
            d.last_seen_ms,
            if d.refused {
                "revoked: refused until `wheel remote allow`"
            } else if d.connected > 0 {
                "connected"
            } else {
                "not connected"
            }
        );
    }
    Ok(())
}

async fn push_test(conn: &mut Conn, event: String) -> Result<(), Fail> {
    let req = conn.req();
    conn.call(
        ClientMsg::PushTest {
            req: Some(req),
            event: event.clone(),
        },
        req,
    )
    .await?;
    println!("sent a {event} test notification");
    Ok(())
}

async fn remote_revoke(conn: &mut Conn, id: String) -> Result<(), Fail> {
    let before = device_list(conn).await?;
    let req = conn.req();
    conn.call(
        ClientMsg::DeviceRevoke {
            req: Some(req),
            id: id.clone(),
        },
        req,
    )
    .await?;
    let after = device_list(conn).await?;
    let lines = stopped(&before, &after);
    if lines.is_empty() {
        println!("{id} was already revoked: refused until `wheel remote allow {id}`");
    }
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

/// A tailnet device takes every client on its machine with it: one line for each device that
/// worked in `before` and is refused or gone in `after`.
fn stopped(before: &[wheel_proto::DeviceInfo], after: &[wheel_proto::DeviceInfo]) -> Vec<String> {
    before
        .iter()
        .filter(|d| !d.refused)
        .filter_map(|d| match after.iter().find(|a| a.id == d.id) {
            Some(a) if !a.refused => None,
            Some(_) => Some(format!("revoked {}  {}: refused until `wheel remote allow {}`", d.id, d.name, d.id)),
            None => Some(format!("revoked {}  {}: forgotten", d.id, d.name)),
        })
        .collect()
}

#[cfg(test)]
mod revoke_tests {
    use wheel_proto::DeviceInfo;

    #[test]
    fn names_each_device_that_stopped_and_how() {
        let d = |id: &str, refused: bool| DeviceInfo { refused, id: id.into(), name: format!("n{id}"), paired_ms: 0, last_seen_ms: 0, connected: 0 };
        let before = [d("d1", false), d("d2", false), d("d3", false), d("d4", true)];
        let after = [d("d1", true), d("d2", true), d("d3", false), d("d4", true)];
        assert_eq!(
            super::stopped(&before, &after),
            ["revoked d1  nd1: refused until `wheel remote allow d1`", "revoked d2  nd2: refused until `wheel remote allow d2`"]
        );
        assert_eq!(super::stopped(&[d("p1", false)], &[]), ["revoked p1  np1: forgotten"]);
    }
}

/// The rows the strip shows, one line each as `strip: <agent> <account> <window> <pct>%[ full]`
/// from `usage.meters` (a metered window the reading lacks draws nothing), then the agents the
/// settings leave out or wheel cannot read.
fn print_strip(board: &wheel_proto::UsageBoard) {
    for agent in board.agents.iter().filter(|a| a.shown) {
        if agent.accounts.is_empty() {
            println!(
                "strip: {} {}",
                agent.id,
                agent.why.clone().unwrap_or_else(|| "no reading".into())
            );
        }
        for account in &agent.accounts {
            let info = &account.usage;
            let Some(r) = &info.reading else {
                println!(
                    "strip: {} {} {}",
                    agent.id,
                    account.name,
                    info.why.clone().unwrap_or_else(|| "no reading".into())
                );
                continue;
            };
            let stale = if info.kind == wheel_proto::UsageKind::Stale {
                format!(" (stale, {} s old)", info.age_secs.unwrap_or(0))
            } else {
                String::new()
            };
            for meter in board.meters.iter().filter(|m| m.agent == agent.id) {
                let Some(w) = r.windows.iter().find(|w| w.id == meter.window) else {
                    continue;
                };
                let full = match meter.level {
                    wheel_proto::UsageMeterLevel::Full => " full",
                    wheel_proto::UsageMeterLevel::Meter => "",
                };
                println!(
                    "strip: {} {} {} {}%{full}{stale}",
                    agent.id, account.name, w.id, w.pct
                );
            }
        }
    }
    for agent in board.agents.iter().filter(|a| !a.shown) {
        println!("agent: {} not shown", agent.id);
    }
}

/// `wheel strip usage`: the built-in strip from the readings wheeld holds, asking it to read only
/// the logins that are due, so a `[strip] command` that runs it often adds no reads.
async fn strip_usage(conn: &mut Conn, text: bool) -> Result<(), Fail> {
    let req = conn.req();
    let ServerMsg::Usage { board, .. } = conn
        .call_within(ClientMsg::Usage { req: Some(req), due_only: true }, req, Duration::from_secs(30))
        .await?
    else {
        return Err(Fail::Other("unexpected reply to usage".into()));
    };
    if text {
        println!("{}", strip_text(&board));
    } else {
        print_strip(&board);
    }
    Ok(())
}

/// The built-in strip as one line: each shown login's name (its folder too when its agent has
/// two or more logins), then each metered window as a five-cell bar, its percentage coloured
/// green, yellow or red, and its id; dim where the reading is stale.
fn strip_text(board: &wheel_proto::UsageBoard) -> String {
    const DIM: &str = "\x1b[2m";
    const RESET: &str = "\x1b[0m";
    let mut parts = Vec::new();
    for agent in board.agents.iter().filter(|a| a.shown) {
        if agent.accounts.is_empty() {
            parts.push(format!("{DIM}{}: {}{RESET}", agent.name, agent.why.as_deref().unwrap_or("no reading")));
        }
        for account in &agent.accounts {
            let name = if agent.accounts.len() > 1 { format!("{} {}", agent.name, account.name) } else { agent.name.clone() };
            let info = &account.usage;
            let Some(reading) = &info.reading else {
                parts.push(format!("{DIM}{name}: {}{RESET}", info.why.as_deref().unwrap_or("no reading")));
                continue;
            };
            let stale = info.kind == wheel_proto::UsageKind::Stale;
            let mut part = format!("{DIM}{name}{RESET}");
            for meter in board.meters.iter().filter(|m| m.agent == agent.id) {
                let Some(w) = reading.windows.iter().find(|w| w.id == meter.window) else { continue };
                let cells = ((w.pct.clamp(0., 100.) / 20.).round()) as usize;
                let colour = if stale { DIM } else if w.pct >= 85. { "\x1b[31m" } else if w.pct >= 60. { "\x1b[33m" } else { "\x1b[32m" };
                part.push_str(&format!(" {colour}{}{}{RESET} {colour}{:.0}%{RESET} {DIM}{}{RESET}", "▮".repeat(cells), "▯".repeat(5 - cells), w.pct, w.id));
            }
            if stale {
                part.push_str(&format!(" {DIM}stale{RESET}"));
            }
            parts.push(part);
        }
    }
    parts.join("   ")
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum NotifyLevel {
    Notice,
    Warning,
    Error,
}

/// `wheel notify`: send a toast to every attached client, or take one down.
async fn notify(
    conn: &mut Conn,
    text: Option<String>,
    level: NotifyLevel,
    id: Option<String>,
    pane: Option<String>,
    buttons: Vec<String>,
    // The folder a command button runs in; none when the toast goes to another machine.
    dir: Option<String>,
    clear: Option<String>,
) -> Result<(), Fail> {
    if let Some(id) = clear {
        return simple(conn, |req| ClientMsg::NotifyClear {
            req: Some(req),
            id,
        })
        .await;
    }
    let Some(text) = text else {
        return Err(Fail::Usage("notify needs the text to show, or --clear <id>".into()));
    };
    let level = match level {
        NotifyLevel::Notice => wheel_proto::NoticeLevel::Notice,
        NotifyLevel::Warning => wheel_proto::NoticeLevel::Warning,
        NotifyLevel::Error => wheel_proto::NoticeLevel::Error,
    };
    let id = id.unwrap_or_else(|| {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        format!("notify-{ms}")
    });
    let buttons = buttons
        .iter()
        .map(|spec| toast_button(spec, dir.as_deref()))
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(why) = wheel_proto::ToastButton::refusal(&buttons, pane.as_deref()) {
        return Err(Fail::Usage(why.into()));
    }
    // A wheeld without `toast_run` would drop the buttons without saying so.
    if !buttons.is_empty() && !conn.offer.as_ref().is_some_and(|offer| offer.ops.contains("toast_run")) {
        return Err(Fail::Daemon("this wheeld has no toast buttons; restart it to get them".into()));
    }
    simple(conn, |req| ClientMsg::Notify {
        req: Some(req),
        id: id.clone(),
        level,
        text,
        pane,
        buttons,
    })
    .await?;
    println!("{id}");
    Ok(())
}

/// A `--button` value: `focus`, `close` or `Label=command`.
fn toast_button(spec: &str, dir: Option<&str>) -> Result<wheel_proto::ToastButton, Fail> {
    use wheel_proto::ToastButton;
    match (spec, spec.split_once('=')) {
        ("focus", _) => Ok(ToastButton::Focus),
        ("close", _) => Ok(ToastButton::Close),
        (_, Some((label, command))) => Ok(ToastButton::Run {
            label: label.trim().to_string(),
            command: command.to_string(),
            dir: dir.map(str::to_string),
            // Another machine's wheeld has no pane of this one's ids.
            pane: dir.and(std::env::var("WHEEL_PANE").ok()),
        }),
        _ => Err(Fail::Usage(format!("--button is focus, close or Label=command, not {spec:?}"))),
    }
}

/// Print each shown agent's accounts as lines, then the strip, and fail with exit 3 when any
/// account's reading is stale or missing, or when no Claude account is there.
async fn usage(conn: &mut Conn) -> Result<(), Fail> {
    let req = conn.req();
    let ServerMsg::Usage { board, .. } = conn
        .call_within(
            ClientMsg::Usage {
                req: Some(req),
                due_only: false,
            },
            req,
            Duration::from_secs(30),
        )
        .await?
    else {
        return Err(Fail::Other("unexpected reply to usage".into()));
    };
    let mut wrong = Vec::new();
    let claude = board.agents.iter().find(|a| a.id == "claude");
    if claude.is_none_or(|a| a.accounts.is_empty()) {
        let why = claude
            .and_then(|a| a.why.clone())
            .unwrap_or_else(|| "no Claude account".into());
        println!("missing: {why}");
        wrong.push(format!("missing: {why}"));
    }
    for agent in board.agents.iter().filter(|a| a.shown) {
        for account in &agent.accounts {
            let info = &account.usage;
            println!("account: {} ({})", account.name, agent.id);
            let why = info.why.clone().unwrap_or_default();
            let Some(r) = &info.reading else {
                println!("missing: {why}");
                wrong.push(format!("{} missing: {why}", account.name));
                continue;
            };
            for w in &r.windows {
                println!(
                    "{}: {}% (resets {}, {} s)",
                    w.id,
                    w.pct,
                    w.resets_at.clone().unwrap_or_else(|| "-".into()),
                    w.length_secs.map_or("-".to_string(), |l| l.to_string())
                );
            }
            if let Some(billing) = &r.billing {
                println!("billing: {billing}");
            }
            if let Some(on) = r.extra_usage {
                println!("extra usage: {}", if on { "on" } else { "off" });
            }
            if let Some(email) = &r.email {
                println!("email: {email}");
            }
            println!("source: {}", info.source);
            println!("age: {} s", info.age_secs.unwrap_or(0));
            if info.kind == wheel_proto::UsageKind::Stale {
                println!("stale: {why}");
                wrong.push(format!("{} stale: {why}", account.name));
            }
        }
    }
    print_strip(&board);
    match wrong.is_empty() {
        true => Ok(()),
        false => Err(Fail::Usage(wrong.join("; "))),
    }
}

async fn term_open(conn: &mut Conn, cwd: Option<String>, cols: u16, rows: u16) -> Result<(), Fail> {
    let req = conn.req();
    match conn
        .call(
            ClientMsg::TermOpen {
                req: Some(req),
                cwd,
                cols,
                rows,
            },
            req,
        )
        .await?
    {
        ServerMsg::TermOpened { id, .. } => {
            println!("{id}");
            Ok(())
        }
        other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
    }
}

/// The space a command acts on: `--space` (an id or a unique name), else the `WHEEL_SPACE` a page run carries,
/// else the space that holds `WHEEL_PANE` right now (it moves with the pane), else None: the
/// daemon has no active space to fall back on, so a call that needs one fails naming `--space`.
/// An empty `--space` or `WHEEL_SPACE` counts as unset: `--space "$WHEEL_SPACE"` in an agent,
/// which wheeld starts without `WHEEL_SPACE`, expands to `--space ""`.
async fn default_space(conn: &mut Conn, space: Option<String>) -> Result<Option<String>, Fail> {
    if let Some(space) = given_space(space, std::env::var("WHEEL_SPACE").ok()) {
        return resolve_space(conn, &space).await.map(Some);
    }
    let Ok(pane) = std::env::var("WHEEL_PANE") else {
        return Ok(None);
    };
    let req = conn.req();
    let ServerMsg::Status { spaces, .. } =
        conn.call(ClientMsg::Status { req: Some(req) }, req).await?
    else {
        return Err(Fail::Other("unexpected reply to status".into()));
    };
    fn holds(node: &wheel_proto::Node, pane: &str) -> bool {
        match node {
            wheel_proto::Node::Pane { id, .. } => id == pane,
            wheel_proto::Node::Split { a, b, .. } => holds(a, pane) || holds(b, pane),
        }
    }
    match spaces.iter().find(|s| s.trees().any(|t| holds(t, &pane))) {
        Some(s) => Ok(Some(s.id.clone())),
        None => Err(Fail::Daemon(format!("no space holds {pane} (WHEEL_PANE)"))),
    }
}

/// The pane that runs this command: its folder names the project an artifact verb reads. A
/// `--space` naming another space than the pane's wins at the daemon.
fn calling_pane() -> Option<String> {
    std::env::var("WHEEL_PANE").ok().filter(|p| !p.is_empty())
}

/// `--space` when it names one, else `WHEEL_SPACE` when it names one.
fn given_space(flag: Option<String>, env: Option<String>) -> Option<String> {
    flag.filter(|s| !s.is_empty()).or_else(|| env.filter(|s| !s.is_empty()))
}

/// The terminal an id names: a terminal id as is, or the terminal a pane id (`p3`) shows.
async fn terminal_id(conn: &mut Conn, id: String) -> Result<String, Fail> {
    if !id.starts_with('p') {
        return Ok(id);
    }
    let req = conn.req();
    let ServerMsg::Status { spaces, .. } =
        conn.call(ClientMsg::Status { req: Some(req) }, req).await?
    else {
        return Err(Fail::Other("unexpected reply to status".into()));
    };
    // A mirror reads and types into its source's terminal.
    match wheel_proto::shown_pane(&spaces, &id).map(|(_, kind)| kind) {
        Some(wheel_proto::PaneKind::Terminal { term, .. }) => Ok(term.clone()),
        Some(_) => Err(Fail::Daemon(format!("{id} is not a terminal pane"))),
        None => Err(Fail::Daemon(format!("no pane {id}"))),
    }
}

/// Pause between `term send`'s text and its keystrokes: long enough for the pty to hand the text
/// to the program as its own read, short enough not to be noticed.
const TERM_SEND_KEY_DELAY: Duration = Duration::from_millis(100);

async fn term_send(
    conn: &mut Conn,
    id: String,
    text: String,
    paste: bool,
    enter: bool,
    keys: Vec<Vec<u8>>,
) -> Result<(), Fail> {
    if text.is_empty() && !enter && keys.is_empty() {
        return Err(Fail::Usage(
            "term send needs text, --enter or at least one --key".into(),
        ));
    }
    if paste && text.is_empty() {
        return Err(Fail::Usage("term send --paste needs text".into()));
    }
    let id = terminal_id(conn, id).await?;
    let mut after = Vec::new();
    if enter {
        after.push(b'\r');
    }
    for key in keys {
        after.extend(key);
    }
    // A TUI with bracketed paste reads text and Enter arriving in one read as a pasted
    // newline, so the keystrokes go in a second write after the text has been consumed.
    let mut chunks = Vec::new();
    if !text.is_empty() {
        chunks.push(if paste {
            // A marker inside the text would end the paste early and type the rest as keys.
            let text = text.replace("\x1b[200~", "").replace("\x1b[201~", "");
            [b"\x1b[200~".as_slice(), text.as_bytes(), b"\x1b[201~"].concat()
        } else {
            text.into_bytes()
        });
    }
    if !after.is_empty() {
        chunks.push(after);
    }
    term_input(conn, &id, chunks).await
}

/// Terminal `id`'s own stream (`GET /term/<id>`) on the wheeld `conn` reached, with its token.
async fn term_stream(conn: &Conn, target: String) -> Result<Ws, Fail> {
    let (url, trust) = &conn.address;
    let url = wheel_proto::sibling_socket(url, &target)
        .ok_or_else(|| Fail::Other("this connection has no address to open a terminal stream on".into()))?;
    let open = async {
        let (shown, request, io) = transport(&url, trust).await?;
        let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
            .max_message_size(Some(wheel_proto::net::MAX_WS_MESSAGE))
            .max_frame_size(Some(wheel_proto::net::MAX_WS_MESSAGE));
        match tokio_tungstenite::client_async_with_config(request, io, Some(config)).await {
            Ok((ws, _)) => Ok(ws),
            // wheeld answers 404 for a terminal that has ended or never was: `no terminal <id>`.
            Err(tokio_tungstenite::tungstenite::Error::Http(reply)) if reply.status() == 404 => Err(Fail::Daemon(
                reply.body().as_deref().map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_else(|| format!("{shown}: no such terminal")),
            )),
            Err(e) => Err(Fail::Connect(format!("connect to {shown}: {e}"))),
        }
    };
    within_link_wait(&url, open).await
}

/// Type `bytes` into terminal `id`, as binary frames on an input-only stream, and wait until wheeld
/// has read them all: it closes in answer to our close only after the frames before it.
async fn term_input(conn: &Conn, id: &str, chunks: Vec<Vec<u8>>) -> Result<(), Fail> {
    use futures_util::{SinkExt as _, StreamExt as _};
    use tokio_tungstenite::tungstenite::Message;
    let mut ws = term_stream(conn, wheel_proto::term_input_target(id)).await?;
    let lost = |e: tokio_tungstenite::tungstenite::Error| Fail::Lost(format!("terminal {id}'s stream: {e}"));
    for (n, bytes) in chunks.into_iter().enumerate() {
        if n > 0 {
            tokio::time::sleep(TERM_SEND_KEY_DELAY).await;
        }
        ws.send(Message::binary(bytes)).await.map_err(lost)?;
    }
    ws.close(None).await.map_err(lost)?;
    while let Some(Ok(message)) = ws.next().await {
        // wheeld closes with why when it types nothing.
        if let Message::Close(Some(frame)) = message {
            if frame.code == tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Policy {
                return Err(Fail::Daemon(format!("terminal {id}: {}", frame.reason)));
            }
        }
    }
    Ok(())
}

async fn term_read(
    conn: &mut Conn,
    id: String,
    until: Option<String>,
    new: bool,
    timeout: f64,
) -> Result<(), Fail> {
    use futures_util::StreamExt as _;
    use tokio_tungstenite::tungstenite::Message;
    use wheel_proto::TermStreamMsg;
    let id = terminal_id(conn, id).await?;
    let mut ws = term_stream(conn, wheel_proto::term_stream_target(&id, None, true)).await?;
    // Bytes of replay (the screen wheeld redraws on attach) still to arrive; with --new they are
    // dropped rather than printed. --timeout 0 still waits for them, or it would print nothing.
    let mut replay_left = 0;
    let mut drop_replay = false;
    let mut attached = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(timeout);
    let mut finder = until.as_deref().map(wheel_proto::TextFinder::new);
    let mut out = std::io::stdout();
    loop {
        // Always drain what is already queued, even with --timeout 0.
        let left = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .max(Duration::from_millis(20));
        match tokio::time::timeout(left, ws.next()).await {
            Err(_) => {
                let replaying = !attached || replay_left > 0;
                if until.is_none() && replaying && tokio::time::Instant::now() < deadline + REPLAY_WAIT {
                    continue;
                }
                return match &until {
                    Some(n) => Err(Fail::Timeout(format!("timed out before {n:?} appeared"))),
                    None => Ok(()),
                };
            }
            Ok(None) => return Err(Fail::Lost(format!("wheeld closed terminal {id}'s stream"))),
            Ok(Some(Err(e))) => return Err(Fail::Lost(format!("terminal {id}'s stream: {e}"))),
            Ok(Some(Ok(Message::Binary(bytes)))) => {
                let replayed = replay_left.min(bytes.len());
                replay_left -= replayed;
                let bytes = if drop_replay { &bytes[replayed..] } else { &bytes[..] };
                out.write_all(bytes).map_err(other)?;
                out.flush().map_err(other)?;
                if finder.as_mut().is_some_and(|f| f.feed(bytes)) {
                    return Ok(());
                }
            }
            Ok(Some(Ok(Message::Text(text)))) => match serde_json::from_str::<TermStreamMsg>(&text) {
                Ok(TermStreamMsg::Attached { replay_bytes, resumed, .. }) => {
                    if attached && !resumed {
                        // The stream fell behind and wheeld redraws the screen; start over.
                        eprintln!("\n[output resynced; replaying {replay_bytes} bytes]");
                        if let Some(f) = finder.as_mut() {
                            f.clear();
                        }
                    }
                    attached = true;
                    replay_left = if resumed { 0 } else { replay_bytes };
                    drop_replay = new && !resumed;
                }
                Ok(TermStreamMsg::Exited { code }) => {
                    eprintln!("\n[terminal exited: {code:?}]");
                    return match until {
                        Some(_) => Err(Fail::Exited(code)),
                        None => Ok(()),
                    };
                }
                Err(_) => {}
            },
            Ok(Some(Ok(_))) => {}
        }
        if tokio::time::Instant::now() >= deadline && until.is_none() && attached && replay_left == 0 {
            return Ok(());
        }
    }
}

/// How long past `--timeout` a read waits for wheeld's replay of the screen.
const REPLAY_WAIT: Duration = Duration::from_secs(5);

fn print_perm_hint(perm: &wheel_proto::PermInfo) {
    eprintln!(
        "\n[waiting on you] {}: {} wants {:?} -- wheel perm answer {} allow|deny",
        perm.id, perm.agent, perm.title, perm.id
    );
}

async fn agent_send(
    conn: &mut Conn,
    agent: String,
    text: String,
    timeout: f64,
    hold: bool,
) -> Result<(), Fail> {
    let req = conn.req();
    // The daemon resolves a pane id to its agent, and events carry the agent's name.
    let agent = match conn
        .call(
            ClientMsg::AgentAttach {
                req: Some(req),
                agent,
            },
            req,
        )
        .await?
    {
        ServerMsg::AgentAttached { agent, .. } => agent,
        // An agent's TUI in a terminal pane: the daemon types the message in and submits it, and
        // the reply shows in that pane, never here.
        ServerMsg::AgentInTerminal { pane, .. } => {
            let req = conn.req();
            let sent = match hold {
                // The person may leave a draft for as long as they like.
                true => conn.call_within(ClientMsg::AgentSendHeld { req: Some(req), agent: pane, text }, req, Duration::from_secs(u32::MAX.into())).await?,
                false => conn.call(ClientMsg::AgentSend { req: Some(req), agent: pane, text }, req).await?,
            };
            let ServerMsg::AgentTyped { pane, agent, queued, .. } = sent
            else {
                return Err(Fail::Other("unexpected reply to agent_send".into()));
            };
            let when = if queued { "queued behind its running turn" } else { "submitted" };
            eprintln!("[sent to {agent} in terminal pane {pane}, {when}; its reply shows in that pane: `wheel agent wait {pane}` waits for it, `wheel term read {pane}` shows it]");
            return Ok(());
        }
        _ => return Err(Fail::Other("unexpected reply to agent_attach".into())),
    };
    let req = conn.req();
    let turn = match conn
        .call(
            ClientMsg::AgentSend {
                req: Some(req),
                agent: agent.clone(),
                text,
            },
            req,
        )
        .await?
    {
        ServerMsg::AgentQueued { turn, .. } => turn,
        // `/clear` in a Codex or pi agent starts a new conversation instead of a turn.
        ServerMsg::Conversation { id, .. } => {
            println!("new conversation {id}");
            return Ok(());
        }
        _ => return Err(Fail::Other("unexpected reply to agent_send".into())),
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(timeout);
    let mut out = std::io::stdout();
    // A request is sent again when more is known about it, and hinted once.
    let mut hinted = std::collections::HashSet::new();
    // Our turn may wait behind others; it starts with the `turn_start` event carrying its id.
    let mut started = false;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let Some(msg) = conn.recv(left).await? else {
            return Err(Fail::Timeout(format!(
                "{agent} did not finish within {timeout}s"
            )));
        };
        match msg {
            ServerMsg::Agent { agent: s, event } if s == agent => match event.event {
                AgentEvent::TurnStart { turn: t } if t == turn => started = true,
                AgentEvent::Text { text } if started => {
                    out.write_all(text.as_bytes()).map_err(other)?;
                    out.flush().map_err(other)?;
                }
                AgentEvent::ToolCall { title, status, .. } if started => {
                    eprintln!("\n[tool] {title} ({status})")
                }
                AgentEvent::TurnEnd {
                    turn: t,
                    stop_reason,
                } if t == turn => {
                    println!();
                    if stop_reason != "end_turn" {
                        eprintln!("[turn ended: {stop_reason}]");
                    }
                    return Ok(());
                }
                AgentEvent::Error {
                    turn: Some(t),
                    message,
                } if t == turn => return Err(Fail::Daemon(message)),
                // The agent process stopped. A turn in flight is lost; a queued one runs after the
                // restart, unless the agent itself ended (its pane closed), which runs nothing more.
                AgentEvent::Error {
                    turn: None,
                    message,
                } if started || message == wheel_proto::AGENT_ENDED => {
                    return Err(Fail::Daemon(message))
                }
                _ => {}
            },
            ServerMsg::PermRequested { perm } if hinted.insert(perm.id.clone()) => print_perm_hint(&perm),
            _ => {}
        }
    }
}

/// Wait for an agent to be ready; print its pane, agent and state.
async fn agent_wait(conn: &mut Conn, agent: String, timeout: f64) -> Result<(), Fail> {
    let req = conn.req();
    let ServerMsg::AgentWaited {
        agent,
        pane,
        state,
        ready,
        ..
    } = conn
        .call_within(
            ClientMsg::AgentWait {
                req: Some(req),
                agent,
                timeout_secs: timeout,
            },
            req,
            Duration::from_secs_f64(timeout) + Duration::from_secs(10),
        )
        .await?
    else {
        return Err(Fail::Other("unexpected reply to agent_wait".into()));
    };
    let state = serde_json::to_string(&state).map_err(other)?;
    if !ready {
        return Err(Fail::Timeout(format!(
            "{agent} was not ready within {timeout}s: {state}"
        )));
    }
    println!("{} {agent} {state}", pane.as_deref().unwrap_or("-"));
    Ok(())
}

/// One row of `agent watch` for every agent pane in `node`, which `space` holds.
fn agent_rows(node: &wheel_proto::Node, space: &wheel_proto::SpaceInfo, out: &mut Vec<serde_json::Value>) {
    match node {
        wheel_proto::Node::Pane {
            id,
            status,
            work,
            name,
            title,
            cwd,
            kind: wheel_proto::PaneKind::Agent { agent, harness, model, .. },
            ..
        } => out.push(serde_json::json!({
            "name": name.as_ref().or(title.as_ref()),
            "space": space.name,
            "cwd": cwd,
            "pane": id,
            "agent": agent,
            "harness": harness,
            "model": model,
            "status": status.as_ref().and_then(|s| serde_json::to_value(s).ok()).and_then(|v| v["kind"].as_str().map(String::from)),
            "work": work,
        })),
        wheel_proto::Node::Pane { .. } => {}
        wheel_proto::Node::Split { a, b, .. } => {
            agent_rows(a, space, out);
            agent_rows(b, space, out);
        }
    }
}

/// `agent watch`: the agent list now and after every change a daemon event announces.
async fn agent_watch(conn: &mut Conn) -> Result<(), Fail> {
    let mut last = String::new();
    loop {
        let req = conn.req();
        let ServerMsg::Status { spaces, .. } = conn.call(ClientMsg::Status { req: Some(req) }, req).await? else {
            return Err(Fail::Other("unexpected reply to status".into()));
        };
        let mut rows = vec![];
        for space in &spaces {
            for root in std::iter::once(&space.root).chain(&space.popped).chain(&space.backgrounded) {
                agent_rows(root, space, &mut rows);
            }
        }
        let line = serde_json::to_string(&rows).map_err(other)?;
        if line != last {
            println!("{line}");
            last = line;
        }
        // Block until an event that can change a row, then let a burst of them settle.
        loop {
            if let Some(ServerMsg::StatusChanged { .. } | ServerMsg::AgentStateChanged { .. } | ServerMsg::Spaces { .. } | ServerMsg::Status { .. }) =
                conn.recv(Duration::from_secs(3600)).await?
            {
                break;
            }
        }
        while conn.recv(Duration::from_millis(100)).await?.is_some() {}
    }
}

/// Print each agent event wheeld sends on one `agent_events_follow` stream, one JSON line each,
/// until the connection ends.
async fn agent_events(conn: &mut Conn, follow: bool) -> Result<(), Fail> {
    if !follow {
        return Err(Fail::Other("wheeld keeps no past agent events; pass --follow to print each one as it happens".into()));
    }
    let req = conn.req();
    let ServerMsg::Ok { .. } = conn.call(ClientMsg::AgentEventsFollow { req: Some(req) }, req).await? else {
        return Err(Fail::Other("unexpected reply to agent_events_follow".into()));
    };
    loop {
        // Agents can be quiet for longer than any one wait; a quiet hour only waits again.
        match conn.recv(Duration::from_secs(3600)).await? {
            Some(ServerMsg::AgentEventsLine { req: r, event }) if r == req => {
                println!("{}", serde_json::to_string(&event).map_err(other)?);
            }
            Some(ServerMsg::AgentEventsMissed { req: r, missed }) if r == req => {
                eprintln!("wheel: this stream fell behind and wheeld dropped {missed} agent events");
            }
            _ => {}
        }
    }
}

/// Hold a voice lease of this command's own with `agent` named until the process is stopped.
async fn agent_voice(conn: &mut Conn, agent: String) -> Result<(), Fail> {
    let req = conn.req();
    let started = std::time::UNIX_EPOCH.elapsed().map(|t| t.as_nanos()).unwrap_or_default();
    // A wheeld without `voice_per_client` takes only `voice`.
    let mine = if conn.offer.as_ref().is_some_and(|offer| offer.has("voice_per_client")) {
        format!("voice.cli-{}-{started}", std::process::id())
    } else {
        "voice".to_owned()
    };
    let ServerMsg::LeaseClaimed { owner, .. } = conn
        .call(ClientMsg::LeaseClaim { req: Some(req), key: mine.clone(), token: None }, req)
        .await?
    else {
        return Err(Fail::Other("unexpected reply to lease_claim".into()));
    };
    simple(conn, |req| ClientMsg::AgentVoice { req: Some(req), agent: Some(agent.clone()) }).await?;
    println!("{agent}");
    let mut sentences = Sentences::default();
    loop {
        match conn.recv(Duration::from_secs(3600)).await? {
            Some(ServerMsg::Lease { key, owner: now }) if key == mine && now.as_deref() != Some(owner.as_str()) => {
                return Err(Fail::Other(format!("another connection took the voice lease ({})", now.unwrap_or_default())));
            }
            Some(ServerMsg::VoiceSaid { turn, text, ms, done, .. }) => {
                for sentence in sentences.push(turn, &text, done) {
                    println!("{ms}ms turn {turn}: {sentence}");
                }
            }
            _ => {}
        }
    }
}

/// Streamed speech cut into finished sentences: one ends at `.`, `!` or `?` followed by
/// whitespace, or at a line break; what is left is a sentence once its stream is done. An
/// interrupted turn's stream never gets `done`, so a new turn drops its half sentence.
#[derive(Default)]
struct Sentences(String, Option<u64>);

impl Sentences {
    fn push(&mut self, turn: u64, text: &str, done: bool) -> Vec<String> {
        if self.1.replace(turn) != Some(turn) {
            self.0.clear();
        }
        self.0.push_str(text);
        let mut out = Vec::new();
        loop {
            let chars: Vec<(usize, char)> = self.0.char_indices().collect();
            let end = chars.windows(2).find_map(|w| match (w[0].1, w[1].1) {
                ('.' | '!' | '?', next) if next.is_whitespace() => Some(w[1].0),
                ('\n', _) => Some(w[0].0),
                _ => None,
            });
            let Some(end) = end else { break };
            let sentence = self.0[..end].trim().to_owned();
            self.0 = self.0[end..].trim_start().to_owned();
            if !sentence.is_empty() {
                out.push(sentence);
            }
        }
        if done {
            let rest = std::mem::take(&mut self.0);
            if !rest.trim().is_empty() {
                out.push(rest.trim().to_owned());
            }
        }
        out
    }
}

/// Every agent pane's agent name in a layout, in pane order.
fn agent_names_in(node: &wheel_proto::Node, out: &mut Vec<String>) {
    match node {
        wheel_proto::Node::Pane {
            kind: wheel_proto::PaneKind::Agent { agent, .. },
            ..
        } => out.push(agent.clone()),
        wheel_proto::Node::Pane { .. } => {}
        wheel_proto::Node::Split { a, b, .. } => {
            agent_names_in(a, out);
            agent_names_in(b, out);
        }
    }
}

/// One agent's context use, read from its attach reply.
async fn context_of(
    conn: &mut Conn,
    agent: String,
) -> Result<(String, Option<wheel_proto::ContextUse>), Fail> {
    let req = conn.req();
    match conn
        .call(
            ClientMsg::AgentAttach {
                req: Some(req),
                agent,
            },
            req,
        )
        .await?
    {
        ServerMsg::AgentAttached { agent, context, .. } => Ok((agent, context)),
        ServerMsg::AgentInTerminal { pane, agent, context, .. } => Ok((format!("{agent} in {pane}"), context)),
        _ => Err(Fail::Other("unexpected reply to agent_attach".into())),
    }
}

/// An `agent_attach` reply for a verb that needs a Wheel agent: an agent's TUI in a terminal
/// pane is refused, naming what reaches it instead.
fn attached(reply: ServerMsg) -> Result<ServerMsg, Fail> {
    match reply {
        ServerMsg::AgentInTerminal { pane, agent, .. } => Err(Fail::Daemon(format!(
            "{agent} runs in terminal pane {pane}, so Wheel has no transcript, queue or controls of it: `wheel agent send` and `wheel agent wait` reach it, and `wheel term read {pane}` shows its screen"
        ))),
        other => Ok(other),
    }
}

/// Print the slash commands an agent reported. The daemon sends them right after the attach reply,
/// when it holds them.
async fn agent_commands(conn: &mut Conn, agent: String, json: bool) -> Result<(), Fail> {
    let req = conn.req();
    let ServerMsg::AgentAttached { agent, .. } = attached(conn
        .call(
            ClientMsg::AgentAttach {
                req: Some(req),
                agent,
            },
            req,
        )
        .await?)?
    else {
        return Err(Fail::Other("unexpected reply to agent_attach".into()));
    };
    let mut commands = None;
    while let Some(msg) = conn.recv(Duration::from_secs(2)).await? {
        match msg {
            ServerMsg::AgentCommands {
                agent: from,
                commands: list,
            } if from == agent => {
                commands = Some(list);
                break;
            }
            // The daemon sends the commands before the title and the notice, so one of them
            // means there are none.
            ServerMsg::AgentTitle { .. } | ServerMsg::AgentNotice { .. } => break,
            _ => {}
        }
    }
    let Some(commands) = commands else {
        return Err(Fail::Other(format!(
            "agent {agent} has not reported its commands yet"
        )));
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&commands).map_err(other)?);
    } else {
        for command in commands {
            println!("{command}");
        }
    }
    Ok(())
}

async fn agent_context(conn: &mut Conn, agent: Option<String>, json: bool) -> Result<(), Fail> {
    let names = match agent {
        Some(agent) => vec![agent],
        None => {
            let req = conn.req();
            let ServerMsg::Status { spaces, .. } =
                conn.call(ClientMsg::Status { req: Some(req) }, req).await?
            else {
                return Err(Fail::Other("unexpected reply to status".into()));
            };
            let mut names = Vec::new();
            for space in &spaces {
                for tree in space.trees() {
                    agent_names_in(tree, &mut names);
                }
            }
            names
        }
    };
    let mut rows = Vec::new();
    for name in names {
        rows.push(context_of(conn, name).await?);
    }
    if json {
        let all: Vec<_> = rows
            .iter()
            .map(|(agent, context)| serde_json::json!({ "agent": agent, "context": context }))
            .collect();
        println!("{}", serde_json::to_string_pretty(&all).map_err(other)?);
        return Ok(());
    }
    for (agent, context) in rows {
        match context {
            Some(c) => println!("{agent} {}/{} tokens ({}%)", c.used, c.size, c.percent()),
            None => println!("{agent} unknown"),
        }
    }
    Ok(())
}

/// Print an agent's config options, or set one. The agent names them, so there is no fixed list:
/// whatever it offers is what prints and what can be set.
async fn agent_config(
    conn: &mut Conn,
    agent: String,
    config: Option<String>,
    value: Option<String>,
    json: bool,
) -> Result<(), Fail> {
    if let Some(config) = config {
        // Listing on a half-typed set would hide the typo behind output that looks like a success.
        let Some(value) = value else {
            return Err(Fail::Other(format!(
                "give a value to set {config} to, or no arguments to list the options"
            )));
        };
        return simple(conn, |req| ClientMsg::AgentConfigSet {
            req: Some(req),
            agent,
            config,
            value,
        })
        .await;
    }
    let req = conn.req();
    let ServerMsg::AgentAttached { config, state, .. } = attached(conn
        .call(
            ClientMsg::AgentAttach {
                req: Some(req),
                agent: agent.clone(),
            },
            req,
        )
        .await?)?
    else {
        return Err(Fail::Other("unexpected reply to agent_attach".into()));
    };
    // While the agent is starting or failed, the list is empty or the dead agent's: either way
    // a restart in progress, not what the agent offers.
    match state {
        AgentState::Starting | AgentState::Failed { .. } => {
            return Err(Fail::Other(format!(
                "{agent}'s agent is restarting; its config options come back once it is ready"
            )));
        }
        AgentState::GaveUp { tries, message } => {
            return Err(Fail::Other(format!(
                "{agent}'s agent gave up after {tries} tries: {message}"
            )));
        }
        AgentState::Switching => {
            return Err(Fail::Other(format!(
                "{agent} is switching to the terminal view"
            )));
        }
        AgentState::Unknown(_) => {
            return Err(Fail::Other(format!(
                "{agent} is in a state this wheel does not know: {}",
                state.phase()
            )));
        }
        AgentState::Ready | AgentState::Busy { .. } => {}
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&config).map_err(other)?);
        return Ok(());
    }
    if config.is_empty() {
        println!("{agent} offers no config options");
        return Ok(());
    }
    for option in config {
        match option.kind {
            ConfigKind::Select { current, choices } => {
                println!("{} = {current}  ({})", option.id, option.name);
                for choice in choices {
                    let mark = if choice.value == current { "*" } else { " " };
                    println!("  {mark} {} — {}", choice.value, choice.name);
                }
            }
            ConfigKind::Boolean { current } => {
                println!("{} = {current}  ({})", option.id, option.name);
                println!("    true\n    false");
            }
            ConfigKind::Unknown => {
                println!(
                    "{}  ({}) — this wheel cannot set it",
                    option.id, option.name
                )
            }
        }
    }
    Ok(())
}

/// Print the conversations an agent's program holds for its directory, newest first, marking the
/// one the agent is in with `*`.
async fn agent_conversations(conn: &mut Conn, agent: String, json: bool, limit: Option<u32>, before: Option<String>, before_id: Option<String>) -> Result<(), Fail> {
    let req = conn.req();
    let ServerMsg::Conversations { conversations, more, .. } = conn
        .call_within(
            ClientMsg::AgentConversationLs {
                req: Some(req),
                agent: agent.clone(),
                limit,
                before,
                before_id,
            },
            req,
            Duration::from_secs(60),
        )
        .await?
    else {
        return Err(Fail::Other(
            "unexpected reply to agent_conversation_ls".into(),
        ));
    };
    // The agent's store belongs to the directory, not to wheel: anything else running the same
    // harness there keeps its conversations in the same place. Saying so beats a filter, since
    // nothing in an entry says which program made it. On stderr, so stdout stays the listing —
    // and so a caller reading the JSON is told too.
    if !conversations.is_empty() {
        eprintln!(
            "[these are every conversation the agent holds for that directory, including ones \
             started outside wheel — a terminal Claude Code agent in it, say]"
        );
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&conversations).map_err(other)?
        );
        return Ok(());
    }
    if conversations.is_empty() {
        eprintln!("[{agent}'s agent holds no conversations for its directory]");
        return Ok(());
    }
    for conversation in &conversations {
        let mark = if conversation.current { "*" } else { " " };
        println!(
            "{mark} {}  {}  {}",
            conversation.id,
            conversation.updated_at.as_deref().unwrap_or("-"),
            conversation.title.as_deref().unwrap_or("-")
        );
        if let Some(reply) = &conversation.last_reply {
            println!("    {reply}");
        }
    }
    if more {
        eprintln!("[older conversations remain: pass --before <the last updated_at above> --before-id <its id>]");
    }
    Ok(())
}

/// Print past conversation `id` of an agent's store, one event per JSON line.
async fn agent_history(conn: &mut Conn, agent: String, id: String) -> Result<(), Fail> {
    let req = conn.req();
    let msg = ClientMsg::AgentConversationHistory { req: Some(req), agent, id: id.clone() };
    let reply = conn.call_within(msg, req, Duration::from_secs(60)).await?;
    let ServerMsg::ConversationHistory { found, events, .. } = reply else {
        return Err(Fail::Other(format!("unexpected reply {reply:?}")));
    };
    if !found {
        return Err(Fail::Other(format!("the agent's store holds no conversation {id}")));
    }
    for event in events {
        println!("{}", serde_json::to_string(&event).map_err(other)?);
    }
    Ok(())
}

/// Move an agent into another conversation (`msg` builds the request from its `req`) and print
/// the agent's id for it.
async fn agent_switch(
    conn: &mut Conn,
    msg: impl FnOnce(u64) -> ClientMsg,
) -> Result<(), Fail> {
    let req = conn.req();
    let msg = msg(req);
    // A real agent takes up to a minute to load a conversation and replay it.
    let reply = conn.call_within(msg, req, Duration::from_secs(120)).await?;
    let ServerMsg::Conversation { id, .. } = reply else {
        return Err(Fail::Other(format!("unexpected reply {reply:?}")));
    };
    println!("{id}");
    Ok(())
}

async fn agent_read(conn: &mut Conn, agent: String, json: bool) -> Result<(), Fail> {
    let req = conn.req();
    let (agent, state, events) = match conn
        .call(
            ClientMsg::AgentAttach {
                req: Some(req),
                agent,
            },
            req,
        )
        .await?
    {
        ServerMsg::AgentAttached { agent, state, events, .. } => (agent, state, events),
        reply @ ServerMsg::AgentInTerminal { .. } => return attached(reply).map(|_| ()),
        _ => return Err(Fail::Other("unexpected reply to agent_attach".into())),
    };
    if json {
        let all = serde_json::json!({ "state": state, "events": events });
        println!("{}", serde_json::to_string_pretty(&all).map_err(other)?);
        return Ok(());
    }
    // A `user` event arrives when the message is queued; `turn_start` says it began running.
    let waiting = wheel_proto::queued_turns(&events);
    // A call is announced `pending` and finished by later `tool_update` events; print where it ended.
    let mut latest: std::collections::HashMap<String, (Option<String>, Option<String>)> =
        std::collections::HashMap::new();
    for event in &events {
        if let AgentEvent::ToolUpdate {
            id, title, status, ..
        } = &event.event
        {
            let entry = latest.entry(id.clone()).or_default();
            if title.is_some() {
                entry.0 = title.clone();
            }
            if status.is_some() {
                entry.1 = status.clone();
            }
        }
    }
    for event in events {
        match event.event {
            AgentEvent::User { turn, text } => {
                let queued = if waiting.contains(&turn) {
                    " (queued)"
                } else {
                    ""
                };
                println!("\n> {text}{queued}")
            }
            AgentEvent::Reload { text, .. } => println!("\n> [{text}] (queued)"),
            AgentEvent::Text { text } => println!("{text}"),
            AgentEvent::Thought { text } => println!("[thought] {text}"),
            AgentEvent::ToolCall {
                id,
                title,
                status,
                content,
                ..
            } => {
                let (new_title, new_status) = latest.remove(&id).unwrap_or_default();
                let title = new_title.unwrap_or(title);
                let status = new_status.unwrap_or(status);
                println!("[tool] {title} ({status})");
                print_tool_content(&content);
            }
            AgentEvent::ToolUpdate {
                id,
                content: Some(content),
                ..
            } => {
                println!("[tool {id}] content now:");
                print_tool_content(&content);
            }
            AgentEvent::Mode { mode } => println!("[mode] {mode}"),
            AgentEvent::Card { card } => match card {
                wheel_proto::CardRef::Pane { pane } => println!("[card] pane {pane}"),
                wheel_proto::CardRef::Artifact { name, scope, .. } => {
                    println!("[card] artifact {name} ({})", scope.name())
                }
                wheel_proto::CardRef::Unknown => println!("[card] of a kind this wheel does not know"),
            },
            AgentEvent::Error { message, .. } => println!("[error] {message}"),
            _ => {}
        }
    }
    eprintln!(
        "[{agent}: {}]",
        serde_json::to_string(&state).map_err(other)?
    );
    Ok(())
}

async fn agent_cancel(conn: &mut Conn, agent: String) -> Result<(), Fail> {
    simple(conn, |req| ClientMsg::AgentCancel {
        req: Some(req),
        agent,
    })
    .await
}

async fn agent_unsend(conn: &mut Conn, agent: String, turn: u64) -> Result<(), Fail> {
    simple(conn, |req| ClientMsg::AgentUnsend {
        req: Some(req),
        agent,
        turn,
    })
    .await
}

/// Change an agent's steps, or only read them, and print the list.
async fn agent_steps(conn: &mut Conn, agent: String, change: Option<StepsChange>, json: bool) -> Result<(), Fail> {
    let req = conn.req();
    let ServerMsg::AgentSteps { entries, .. } = conn.call(ClientMsg::AgentSteps { req: Some(req), agent, change }, req).await? else {
        return Err(Fail::Other("unexpected reply to agent_steps".into()));
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&entries).map_err(other)?);
        return Ok(());
    }
    for step in entries {
        let mark = match step.status.as_str() {
            "completed" => "[x]",
            "in_progress" => "[>]",
            _ => "[ ]",
        };
        println!("{mark} {}", step.content);
    }
    Ok(())
}

async fn agent_send_now(conn: &mut Conn, agent: String, turn: u64) -> Result<(), Fail> {
    simple(conn, |req| ClientMsg::AgentSendNow {
        req: Some(req),
        agent,
        turn,
    })
    .await
}

async fn agent_clear_queue(conn: &mut Conn, agent: String) -> Result<(), Fail> {
    simple(conn, |req| ClientMsg::AgentClearQueue {
        req: Some(req),
        agent,
    })
    .await
}

/// Text indented under its tool row; a diff by its path and line counts, never its text.
fn print_tool_content(content: &[ToolContent]) {
    for item in content {
        match item {
            ToolContent::Text { text } => {
                for line in text.lines() {
                    println!("  {line}");
                }
            }
            ToolContent::Diff {
                path,
                old_text,
                new_text,
            } => println!(
                "  diff {path} (-{} +{} lines)",
                old_text.as_deref().map_or(0, |t| t.lines().count()),
                new_text.lines().count()
            ),
            ToolContent::Unknown => println!("  (content this wheel cannot show)"),
        }
    }
}

async fn perm_list(conn: &mut Conn) -> Result<(), Fail> {
    let req = conn.req();
    let ServerMsg::Status { perms, .. } =
        conn.call(ClientMsg::Status { req: Some(req) }, req).await?
    else {
        return Err(Fail::Other("unexpected reply to status".into()));
    };
    println!("{}", serde_json::to_string_pretty(&perms).map_err(other)?);
    Ok(())
}

/// The id of the waiting request `target` names: a request id as it is, else the one request the
/// agent pane or agent `target` has waiting.
async fn perm_id(conn: &mut Conn, target: String) -> Result<String, Fail> {
    let req = conn.req();
    let ServerMsg::Status { perms, .. } =
        conn.call(ClientMsg::Status { req: Some(req) }, req).await?
    else {
        return Err(Fail::Other("unexpected reply to status".into()));
    };
    if perms.iter().any(|p| p.id == target) {
        return Ok(target);
    }
    let req = conn.req();
    let attached = conn
        .call(
            ClientMsg::AgentAttach {
                req: Some(req),
                agent: target.clone(),
            },
            req,
        )
        .await;
    let Ok(ServerMsg::AgentAttached { agent, .. }) = attached else {
        // Not a pane or agent either: the daemon says no such request when it is asked.
        return Ok(target);
    };
    let mut waiting = perms.iter().filter(|p| p.agent == agent);
    match (waiting.next(), waiting.next()) {
        (Some(p), None) => Ok(p.id.clone()),
        (None, _) => Err(Fail::Daemon(format!(
            "{target} has no permission request waiting"
        ))),
        (Some(_), Some(_)) => Err(Fail::Daemon(format!(
            "{target} has several permission requests waiting; name one by its id (wheel perm list)"
        ))),
    }
}

async fn perm_wait(conn: &mut Conn, timeout: f64) -> Result<(), Fail> {
    let req = conn.req();
    if let ServerMsg::Status { perms, .. } =
        conn.call(ClientMsg::Status { req: Some(req) }, req).await?
    {
        if let Some(perm) = perms.into_iter().next() {
            println!("{}", serde_json::to_string_pretty(&perm).map_err(other)?);
            return Ok(());
        }
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(timeout);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        match conn.recv(left).await? {
            None => {
                return Err(Fail::Timeout(format!(
                    "no permission request within {timeout}s"
                )))
            }
            Some(ServerMsg::PermRequested { perm }) => {
                println!("{}", serde_json::to_string_pretty(&perm).map_err(other)?);
                return Ok(());
            }
            Some(_) => {}
        }
    }
}

/// One console message as a line (or, with `json`, as an object), flushed so a pipe sees it now.
fn print_console(entry: &wheel_proto::ConsoleEntry, json: bool) {
    use std::io::Write as _;
    if json {
        println!("{}", serde_json::to_string(entry).unwrap_or_default());
    } else {
        let at = match (&entry.url, entry.line) {
            (Some(url), Some(line)) => format!(" ({url}:{line})"),
            (Some(url), None) => format!(" ({url})"),
            _ => String::new(),
        };
        println!("{} {:<5} {}{at}", utc(entry.time), entry.level, entry.text);
    }
    let _ = std::io::stdout().flush();
}

/// Unix milliseconds as `2026-10-29T14:03:09.123Z`.
fn utc(ms: u64) -> String {
    let secs = ms / 1000;
    let days = (secs / 86400) as i64;
    let rest = secs % 86400;
    // Civil date from a day count (Howard Hinnant's algorithm).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        ms % 1000
    )
}

/// What a browser pane's page answers to inspect op `action`, as text.
async fn inspect_text(conn: &mut Conn, pane: &str, action: &str, arg: Option<String>, on: Option<String>) -> Result<String, Fail> {
    let req = conn.req();
    let msg = ClientMsg::PaneInspect { req: Some(req), pane: pane.into(), action: action.into(), arg, path: None, on };
    match conn.call_within(msg, req, Duration::from_secs(60)).await? {
        ServerMsg::Inspected { text, .. } => Ok(text),
        other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
    }
}

/// An act on a browser pane (`click`, `type`, `set`, `key`, `scroll`): the request goes as JSON, the page's account of what it did is printed.
async fn drive_pane(conn: &mut Conn, pane: &str, action: &str, request: serde_json::Value, on: Option<String>) -> Result<(), Fail> {
    println!("{}", inspect_text(conn, pane, action, Some(request.to_string()), on).await?);
    Ok(())
}

async fn wait_reload(conn: &mut Conn, pane: String, timeout: f64) -> Result<(), Fail> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(timeout);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        match conn.recv(left).await? {
            None => {
                return Err(Fail::Timeout(format!(
                    "no change in {pane}'s folder within {timeout}s"
                )))
            }
            Some(ServerMsg::PaneReload { pane: changed, .. }) if changed == pane => {
                let at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(other)?
                    .as_millis();
                println!("pane_reload {pane} at {at}");
                return Ok(());
            }
            Some(_) => {}
        }
    }
}

/// Wait for the next settings broadcast (a frame with no `req`, which a reply never is) and print
/// it. The space is the one the daemon resolved the list for, `machine-wide` when it resolved
/// against none, so a script can tell a machine write from a project write.
async fn config_watch(conn: &mut Conn, timeout: f64, json: bool) -> Result<(), Fail> {
    // The connection is up and the broadcast will be heard: a script that writes after this line
    // cannot miss it.
    eprintln!("watching settings");
    let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(timeout);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        match conn.recv(left).await? {
            None => {
                return Err(Fail::Timeout(format!(
                    "no settings broadcast within {timeout}s"
                )))
            }
            Some(ServerMsg::Settings {
                req: None,
                space,
                settings,
            }) => {
                if json {
                    let record = serde_json::json!({ "space": space, "settings": settings });
                    println!("{}", serde_json::to_string_pretty(&record).map_err(other)?);
                    return Ok(());
                }
                println!(
                    "settings space={}",
                    space.as_deref().unwrap_or("machine-wide")
                );
                for s in &settings {
                    let origin = match s.origin {
                        SettingOrigin::Project => "project",
                        SettingOrigin::Machine => "machine",
                        SettingOrigin::Default => "default",
                    };
                    println!("{} = {}   ({origin})", s.key, s.value);
                    if let Some(problem) = &s.problem {
                        println!("  problem: {problem}");
                    }
                }
                return Ok(());
            }
            Some(_) => {}
        }
    }
}

fn work_pane(pane: Option<String>) -> Result<String, Fail> {
    pane.filter(|p| !p.is_empty())
        .ok_or_else(|| Fail::Other("no pane: run this in a Wheel pane or pass --pane".into()))
}

async fn simple(conn: &mut Conn, make: impl FnOnce(u64) -> ClientMsg) -> Result<(), Fail> {
    let req = conn.req();
    conn.call(make(req), req).await?;
    Ok(())
}

/// Send a request that makes something and print the new id.
async fn create(conn: &mut Conn, make: impl FnOnce(u64) -> ClientMsg) -> Result<(), Fail> {
    let req = conn.req();
    match conn.call(make(req), req).await? {
        ServerMsg::Created { id, .. } => {
            println!("{id}");
            Ok(())
        }
        other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
    }
}

async fn space_ls(conn: &mut Conn, flat: bool) -> Result<(), Fail> {
    fn pane_ids(node: &wheel_proto::Node, out: &mut Vec<String>) {
        match node {
            wheel_proto::Node::Pane { id, .. } => out.push(id.clone()),
            wheel_proto::Node::Split { a, b, .. } => {
                pane_ids(a, out);
                pane_ids(b, out);
            }
        }
    }
    let req = conn.req();
    let ServerMsg::Status {
        spaces, watches, ..
    } = conn.call(ClientMsg::Status { req: Some(req) }, req).await?
    else {
        return Err(Fail::Other("unexpected reply to status".into()));
    };
    if flat {
        let rows: Vec<_> = spaces
            .iter()
            .map(|space| {
                let mut panes = Vec::new();
                for tree in space.trees() {
                    pane_ids(tree, &mut panes);
                }
                let ids = |trees: &[wheel_proto::Node]| {
                    let mut ids = Vec::new();
                    for tree in trees {
                        pane_ids(tree, &mut ids);
                    }
                    ids
                };
                serde_json::json!({
                    "id": space.id, "name": space.name, "cwd": space.first_cwd(),
                    "status": space.status, "panes": panes,
                    "popped": ids(&space.popped), "backgrounded": ids(&space.backgrounded),
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows).map_err(other)?);
        return Ok(());
    }
    // Each web pane's node names only its artifact's scope and name; the daemon owns the roots, so
    // the folder it resolved comes back with the watch rather than being recomputed here.
    let mut layout = serde_json::json!({ "spaces": spaces, "web_panes": watches });
    mark_sites(&mut layout["spaces"]);
    println!("{}", serde_json::to_string_pretty(&layout).map_err(other)?);
    Ok(())
}

/// A status as `space status` prints it: its name, and for `needs_you` how many requests wait.
fn status_words(status: Option<&wheel_proto::PaneStatus>) -> String {
    use wheel_proto::PaneStatus;
    match status {
        None => "-".into(),
        Some(PaneStatus::NeedsYou {
            waiting,
            reason: None,
        }) => format!("needs_you  waiting {waiting}"),
        Some(PaneStatus::NeedsYou {
            waiting,
            reason: Some(reason),
        }) => format!("needs_you  waiting {waiting}  {reason}"),
        Some(PaneStatus::Stopped { reason: None }) => "stopped".into(),
        Some(PaneStatus::Stopped { reason: Some(reason) }) => format!("stopped  {reason}"),
        Some(PaneStatus::Working { progress: None, .. }) => "working".into(),
        Some(PaneStatus::Working { progress: Some(progress), .. }) => format!("working  {progress}%"),
        Some(PaneStatus::Done) => "done".into(),
        Some(PaneStatus::Idle) => "idle".into(),
    }
}

/// Each space's status and waiting count, with one indented line per pane.
async fn space_status(conn: &mut Conn) -> Result<(), Fail> {
    fn walk(
        node: &wheel_proto::Node,
        out: &mut Vec<(String, String, Option<wheel_proto::PaneStatus>)>,
    ) {
        match node {
            wheel_proto::Node::Pane {
                id, kind, status, ..
            } => {
                let kind = serde_json::to_value(kind)
                    .ok()
                    .and_then(|v| v["kind"].as_str().map(str::to_owned))
                    .unwrap_or_default();
                out.push((id.clone(), kind, status.clone()));
            }
            wheel_proto::Node::Split { a, b, .. } => {
                walk(a, out);
                walk(b, out);
            }
        }
    }
    let req = conn.req();
    let ServerMsg::Status { spaces, .. } =
        conn.call(ClientMsg::Status { req: Some(req) }, req).await?
    else {
        return Err(Fail::Other("unexpected reply to status".into()));
    };
    for space in &spaces {
        println!("{}  {}", space.name, status_words(space.status.as_ref()));
        let mut panes = Vec::new();
        for tree in space.trees() {
            walk(tree, &mut panes);
        }
        for (pane, kind, status) in panes {
            let site = match space.site_of(&pane) {
                Some(wheel_proto::PaneSite::Popped) => "  popped",
                Some(wheel_proto::PaneSite::Backgrounded) => "  backgrounded",
                _ => "",
            };
            println!("  {pane}  {kind}  {}{site}", status_words(status.as_ref()));
        }
    }
    Ok(())
}

/// One artifact for a person to read: what it is, where the daemon resolved its page to, which
/// wheel.toml holds its entry, what the entry asks for, and every problem it has — a problem is part of the record, so it
/// prints here as well as in `--json`, never only in the daemon's log.
fn print_artifact(a: &wheel_proto::ArtifactInfo) {
    println!("{} {} — {}", a.scope.name(), a.name, a.title);
    if let Some(description) = &a.description {
        println!("  {description}");
    }
    if let Some(renderer) = &a.renderer {
        println!("  a post, drawn by {renderer}");
    }
    if let Some(pane) = &a.reply_to {
        println!("  Send types its answer into pane {pane}");
    }
    if let Some(url) = &a.webhook {
        println!(
            "  Send posts to {}",
            url.split(['?', '#']).next().unwrap_or_default()
        );
    }
    match (&a.url, &a.page) {
        (Some(url), _) => println!("  kind url: {url}"),
        (None, Some(page)) => println!("  {}/{page}", a.dir.trim_end_matches('/')),
        (None, None) => println!("  {}", a.dir),
    }
    println!("  entry in {}", a.entry);
    if let Some(pane) = &a.ends_with_pane {
        println!("  deleted when the agent in pane {pane} ends");
    }
    if let Some(at) = a.expires_at {
        println!("  deleted at {at} (Unix seconds)");
    }
    match (&a.command, a.every) {
        (Some(command), Some(secs)) => println!("  refresh: {command}  (every {secs}s)"),
        (Some(command), None) => println!("  refresh: {command}  (on open and on demand)"),
        (None, Some(secs)) => println!("  every {secs}s"),
        (None, None) => {}
    }
    for problem in &a.problems {
        println!("  problem: {problem}");
    }
    for e in &a.history {
        let verb = match e.action {
            wheel_proto::ArtifactAction::Made => "made".to_string(),
            wheel_proto::ArtifactAction::Changed => format!("changed {}", e.file.as_deref().unwrap_or("?")),
            wheel_proto::ArtifactAction::Removed => "removed".to_string(),
        };
        println!("  {verb} {} by {}", utc(e.at.saturating_mul(1000)), author(e));
    }
}

/// Who an artifact event names: the agent, its harness and conversation, and the pane.
fn author(e: &wheel_proto::ArtifactEvent) -> String {
    let mut who = e.agent.clone().unwrap_or_else(|| "no agent".into());
    if let Some(harness) = &e.harness {
        who.push_str(&format!(" ({harness})"));
    }
    who.push_str(&format!(" in pane {}", e.pane));
    if let Some(name) = &e.pane_name {
        who.push_str(&format!(" \"{name}\""));
    }
    if let Some(c) = &e.conversation {
        who.push_str(&format!(", conversation {c}"));
    }
    who
}

/// Send a request about one artifact and take the record it replies with.
async fn artifact_of(
    conn: &mut Conn,
    msg: impl FnOnce(u64) -> ClientMsg,
) -> Result<wheel_proto::ArtifactInfo, Fail> {
    let req = conn.req();
    match conn.call(msg(req), req).await? {
        ServerMsg::Artifact { artifact, .. } => Ok(artifact),
        other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
    }
}

/// A length of time as whole seconds: a whole number and one of s, m, h, d.
fn parse_duration(text: &str) -> Result<u64, String> {
    let bad =
        || format!("{text:?} is not a duration: a whole number and s, m, h or d, like 30m or 2h");
    let split = text.find(|c: char| !c.is_ascii_digit()).ok_or_else(bad)?;
    let (digits, unit) = text.split_at(split);
    let n: u64 = digits.parse().map_err(|_| bad())?;
    let unit = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        _ => return Err(bad()),
    };
    match n.checked_mul(unit) {
        Some(0) => Err("a duration must be longer than zero".into()),
        Some(secs) => Ok(secs),
        None => Err(bad()),
    }
}

/// Make an artifact and print its folder's absolute path, the one thing a script needs next.
#[allow(clippy::too_many_arguments)]
async fn artifact_new(
    conn: &mut Conn,
    name: String,
    scope: Option<ArtifactScope>,
    space: Option<String>,
    path: Option<PathBuf>,
    ends_with_pane: Option<String>,
    expires_in: Option<u64>,
    renderer: Option<String>,
    files: Vec<PathBuf>,
    reply_to: Option<String>,
    webhook: Option<String>,
    description: Option<String>,
    url: Option<String>,
    remote: bool,
) -> Result<(), Fail> {
    let path = path.map(from_here).transpose()?;
    let mut files = post_files(files, if remote { Disk::There(conn) } else { Disk::Here }).await?;
    // A snapshot is read from this machine's checkout into a file here, which another machine's
    // wheeld can neither match to its patch nor copy.
    let snapshot = if remote { None } else { patch_snapshot(&files)? };
    if let Some(snapshot) = &snapshot {
        if files.iter().any(|f| f.name == SNAPSHOT) {
            return Err(Fail::Other(format!(
                "{SNAPSHOT} would be in the post twice: the post holds a patch, whose snapshot takes that name"
            )));
        }
        files.push(wheel_proto::PostFile {
            name: SNAPSHOT.into(),
            from: snapshot.path().display().to_string(),
        });
    }
    let artifact = artifact_of(conn, |req| ClientMsg::ArtifactNew {
        req: Some(req),
        name,
        scope,
        space,
        pane: calling_pane(),
        path: path.map(|p| p.display().to_string()),
        ends_with_pane,
        expires_in,
        renderer,
        files,
        reply_to,
        webhook,
        description,
        url,
        by: std::env::var("WHEEL_PANE").ok().filter(|p| !p.is_empty()),
    })
    .await?;
    drop(snapshot);
    println!("{}", artifact.url.as_deref().unwrap_or(&artifact.dir));
    eprintln!(
        "[{} artifact {} — {}]",
        artifact.scope.name(),
        artifact.name,
        artifact.title
    );
    Ok(())
}

/// The post file holding a patch's snapshot: `{"files": {"<path>": "<contents>"}}`.
const SNAPSHOT: &str = "snapshot.json";
/// yourturn's limits on what one review snapshots.
const SNAPSHOT_FILES: usize = 100;
const SNAPSHOT_FILE_BYTES: u64 = 1 << 20;
const SNAPSHOT_BYTES: u64 = 10 << 20;

/// For a post holding a `.patch` or `.diff`, every file the patch's new side names, read now from
/// the working tree (the git checkout around this directory, else this directory), so the page can
/// show the lines around each hunk after the tree moves on. Written to a temporary file the daemon
/// copies into the post; None when the post holds no patch or the patch names no readable file.
fn patch_snapshot(files: &[wheel_proto::PostFile]) -> Result<Option<Scratch>, Fail> {
    let patches: Vec<&wheel_proto::PostFile> = files
        .iter()
        .filter(|f| {
            Path::new(&f.name)
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("patch") || x.eq_ignore_ascii_case("diff"))
        })
        .collect();
    if patches.is_empty() {
        return Ok(None);
    }
    let here = std::env::current_dir().map_err(|e| Fail::Other(format!("this directory: {e}")))?;
    // The checkout's top: the nearest folder up from here holding `.git` (a folder, or the file
    // a linked worktree has).
    let root = here
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
        .unwrap_or(here);
    let mut paths: Vec<String> = Vec::new();
    for patch in patches {
        let bytes = std::fs::read(&patch.from)
            .map_err(|e| Fail::Other(format!("{}: {e}", patch.from)))?;
        for path in patched_paths(&String::from_utf8_lossy(&bytes)) {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    let snapshot = snapshot_of(&root, &paths);
    if snapshot.is_empty() {
        return Ok(None);
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file = Scratch(std::env::temp_dir().join(format!(
        "wheel-snapshot-{}-{nanos}.json",
        std::process::id()
    )));
    let bytes = serde_json::to_vec(&serde_json::json!({ "files": snapshot })).map_err(other)?;
    std::fs::write(file.path(), bytes)
        .map_err(|e| Fail::Other(format!("write {}: {e}", file.path().display())))?;
    Ok(Some(file))
}

/// A temporary file, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The paths a patch's `+++` lines name, less the `b/` prefix and any timestamp; a deleted file
/// (`/dev/null`) and a path that could leave the checkout (absolute, or with `..`) are left out.
fn patched_paths(patch: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in patch.lines() {
        let Some(path) = line.strip_prefix("+++ ") else { continue };
        let path = path.split('\t').next().unwrap_or("").trim_end();
        let path = path.strip_prefix("b/").unwrap_or(path);
        let plain = !path.is_empty()
            && Path::new(path)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)));
        if plain && !out.iter().any(|p| p == path) {
            out.push(path.to_string());
        }
    }
    out
}

/// Each path's contents under `root` that is a UTF-8 file of at most a megabyte, up to 100 files
/// and 10 MB in all. A path whose real location, links followed, is outside `root` is skipped, so a
/// patch naming a link to a key elsewhere never copies the key.
fn snapshot_of(root: &Path, paths: &[String]) -> serde_json::Map<String, serde_json::Value> {
    let mut out = serde_json::Map::new();
    let Ok(root) = root.canonicalize() else { return out };
    let mut total = 0;
    for path in paths {
        if out.len() == SNAPSHOT_FILES {
            break;
        }
        let Ok(file) = root.join(path).canonicalize() else { continue };
        if !file.starts_with(&root) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&file) else { continue };
        if !meta.is_file() || meta.len() > SNAPSHOT_FILE_BYTES || total + meta.len() > SNAPSHOT_BYTES {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        total += meta.len();
        out.insert(path.clone(), serde_json::Value::String(text));
    }
    out
}

/// What a post holds: each file given, under its own name, and for a markdown file every local
/// image it shows (`![alt](path)`) and every file it links (`[text](path)`), under the path the
/// markdown writes it with, so the copied post reads as the original did.
async fn post_files(files: Vec<PathBuf>, mut disk: Disk<'_>) -> Result<Vec<wheel_proto::PostFile>, Fail> {
    let mut out: Vec<wheel_proto::PostFile> = Vec::new();
    let mut add = |name: String, from: PathBuf| -> Result<(), Fail> {
        if let Some(have) = out.iter().find(|f| f.name == name) {
            if have.from == from.display().to_string() {
                return Ok(());
            }
            return Err(Fail::Other(format!(
                "{name} would be in the post twice, from {} and {}",
                have.from,
                from.display()
            )));
        }
        out.push(wheel_proto::PostFile {
            name,
            from: from.display().to_string(),
        });
        Ok(())
    };
    for file in files {
        let file = from_here(file)?;
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| Fail::Other(format!("{} names no file", file.display())))?;
        if !disk.is_file(&file).await? {
            return Err(Fail::Other(format!("{} is not a file", file.display())));
        }
        if file
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("md"))
        {
            let text = disk.read_to_string(&file).await?;
            let dir = file.parent().map(PathBuf::from).unwrap_or_default();
            for (reference, image) in markdown_references(&text) {
                let from = dir.join(&reference);
                if !disk.is_file(&from).await? {
                    // A missing image is a broken page; a link to something that is not a file
                    // here (a page elsewhere, a folder) is left as written.
                    if !image {
                        continue;
                    }
                    return Err(Fail::Other(format!(
                        "{} points at {reference}, which is not a file ({})",
                        file.display(),
                        from.display()
                    )));
                }
                add(reference, from)?;
            }
        }
        add(name, file)?;
    }
    Ok(out)
}

/// The machine a post's files are on: this one, or the one whose wheeld `--server` reaches, which
/// is then asked about them.
enum Disk<'a> {
    Here,
    There(&'a mut Conn),
}

impl Disk<'_> {
    async fn is_file(&mut self, path: &Path) -> Result<bool, Fail> {
        let Disk::There(conn) = self else { return Ok(path.is_file()) };
        let req = conn.req();
        // No line and no context asks only whether the file is there.
        let msg = ClientMsg::FilePeek { req: Some(req), path: path.display().to_string(), cwd: None, line: None, context: Some(0) };
        let ServerMsg::FilePeek { found, .. } = conn.call(msg, req).await? else {
            return Err(Fail::Other("unexpected reply to file_peek".into()));
        };
        Ok(found)
    }

    async fn read_to_string(&mut self, path: &Path) -> Result<String, Fail> {
        let fail = |why: String| Fail::Other(format!("{}: {why}", path.display()));
        let Disk::There(conn) = self else { return std::fs::read_to_string(path).map_err(|e| fail(e.to_string())) };
        let ask = wheel_proto::fetch::Ask { path: path.display().to_string(), any: true, ..Default::default() };
        let reply = get_file(conn, ask).await?;
        if reply.status != 200 {
            return Err(fail(reply.error()));
        }
        String::from_utf8(reply.body).map_err(|e| fail(e.to_string()))
    }
}

/// The local files a markdown text points at, each with whether it is shown as an image
/// (`![alt](target)`) or linked (`[text](target)`), anywhere in a line outside a fenced code block
/// or an inline code span. A target is less a quoted title, a `?query`, a `#fragment` and a leading
/// `./`; a URL, a `mailto:`-style address, an absolute path and anything with `..` is skipped.
fn markdown_references(text: &str) -> Vec<(String, bool)> {
    let mut found: Vec<(String, bool)> = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let prose = line
            .split('`')
            .step_by(2)
            .collect::<Vec<_>>()
            .join(" ");
        let mut from = 0;
        while let Some(at) = prose[from..].find("](") {
            let close = from + at;
            let rest = &prose[close + 2..];
            let Some(end) = rest.find(')') else { break };
            from = close + 2 + end + 1;
            let Some(open) = label_start(&prose[..close]) else { continue };
            let image = prose[..open].ends_with('!');
            let Some(target) = local_target(&rest[..end]) else { continue };
            if !found.iter().any(|(f, _)| *f == target) {
                found.push((target, image));
            } else if image {
                for entry in found.iter_mut().filter(|(f, _)| *f == target) {
                    entry.1 = true;
                }
            }
        }
    }
    found
}

/// Where the `[` that opens the label ending at the end of `before` is, skipping any `[...]` pair
/// inside the label (an image used as the link's text).
fn label_start(before: &str) -> Option<usize> {
    let mut depth = 0;
    for (at, c) in before.char_indices().rev() {
        match c {
            ']' => depth += 1,
            '[' if depth == 0 => return Some(at),
            '[' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// The file a markdown target names in the post's folder, or None for a URL, an address with a
/// scheme, an absolute path, a `..` path or a bare `#fragment`.
fn local_target(inner: &str) -> Option<String> {
    let mut target = inner.trim();
    for quote in ['"', '\''] {
        if let Some(at) = target.find(&format!(" {quote}")) {
            if target.ends_with(quote) {
                target = target[..at].trim_end();
            }
        }
    }
    let mut target = target.split(['?', '#']).next().unwrap_or("");
    while let Some(rest) = target.strip_prefix("./") {
        target = rest;
    }
    let scheme = target.split_once(':').is_some_and(|(head, _)| {
        head.starts_with(|c: char| c.is_ascii_alphabetic())
            && head
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    let local = !target.is_empty()
        && !scheme
        && !target.starts_with('/')
        && !target.split('/').any(|part| part == "..");
    local.then(|| target.to_string())
}

/// A path to send the daemon as it was written, made absolute — a relative one means this
/// directory rather than the daemon's — with its links left for the daemon to follow, so a folder
/// that is not there yet can be named and a link keeps its own name. [`absolute`] resolves one.
fn from_here(path: PathBuf) -> Result<PathBuf, Fail> {
    if path.is_absolute() {
        return Ok(path);
    }
    Ok(std::env::current_dir()
        .map_err(|e| Fail::Other(format!("read the current directory: {e}")))?
        .join(path))
}

/// Register an existing page and print its record: the page's path on stdout for a script, like
/// `artifact new`, or the whole record as JSON.
#[allow(clippy::too_many_arguments)]
async fn artifact_add(
    conn: &mut Conn,
    path: PathBuf,
    name: Option<String>,
    scope: Option<ArtifactScope>,
    space: Option<String>,
    title: Option<String>,
    description: Option<String>,
    command: Option<String>,
    every: Option<u64>,
    json: bool,
) -> Result<(), Fail> {
    let path = from_here(path)?.display().to_string();
    let artifact = artifact_of(conn, |req| ClientMsg::ArtifactAdd {
        req: Some(req),
        path,
        name,
        scope,
        space,
        pane: calling_pane(),
        title,
        description,
        command,
        every,
    })
    .await?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&artifact).map_err(other)?
        );
    } else {
        print_artifact(&artifact);
    }
    Ok(())
}

/// Delete an artifact's entry: the folder it named, which is left as it was, on stdout for a
/// script, and which entry went from which file on stderr.
async fn artifact_remove(
    conn: &mut Conn,
    name: String,
    scope: Option<ArtifactScope>,
    space: Option<String>,
) -> Result<(), Fail> {
    let was = artifact_of(conn, |req| ClientMsg::ArtifactRemove {
        req: Some(req),
        name,
        scope,
        space,
        pane: calling_pane(),
    })
    .await?;
    println!("{}", was.dir);
    eprintln!(
        "[removed {} artifact {} from {}; its folder is left as it was]",
        was.scope.name(),
        was.name,
        was.entry
    );
    Ok(())
}

/// Ask a person to make an ad hoc artifact permanent, and print its folder once they allow it.
async fn artifact_promote(
    conn: &mut Conn,
    name: String,
    to: ArtifactScope,
    scope: Option<ArtifactScope>,
    space: Option<String>,
    from: Option<String>,
) -> Result<(), Fail> {
    let req = conn.req();
    let msg = ClientMsg::ArtifactPromote {
        req: Some(req),
        name,
        to,
        scope,
        space,
        pane: calling_pane(),
        from,
    };
    // A person answers the request, so wait as long as the daemon keeps it open.
    let ServerMsg::Artifact { artifact: now, .. } = conn
        .call_within(msg, req, Duration::from_secs(3600))
        .await?
    else {
        return Err(Fail::Other("unexpected reply to artifact promote".into()));
    };
    println!("{}", now.dir);
    eprintln!(
        "[promoted {} artifact {} in {}; its folder is left as it was]",
        now.scope.name(),
        now.name,
        now.entry
    );
    Ok(())
}

/// One line per built-in: `<name>  shipped N  installed M|not installed`, then one indented line
/// per edited file.
fn print_builtins(builtins: &[wheel_proto::BuiltinInfo]) {
    for b in builtins {
        let installed = b
            .installed_version
            .map_or("not installed".to_string(), |v| format!("installed {v}"));
        println!("{}  shipped {}  {installed}", b.name, b.shipped_version);
        for file in &b.edited_files {
            println!("  edited: {file}");
        }
    }
}

/// Run one built-in request and print every built-in as it now stands. An update that found
/// edited files and was given no choice prints their diffs and exits 1.
async fn builtin(conn: &mut Conn, command: BuiltinCommand) -> Result<(), Fail> {
    let json = matches!(command, BuiltinCommand::Ls { json: true });
    let req = conn.req();
    let msg = match command {
        BuiltinCommand::Ls { .. } => ClientMsg::BuiltinLs { req: Some(req) },
        BuiltinCommand::Install { name } => ClientMsg::BuiltinInstall {
            req: Some(req),
            name,
        },
        BuiltinCommand::Update {
            name,
            keep_edited,
            replace_edited,
        } => ClientMsg::BuiltinUpdate {
            req: Some(req),
            name,
            on_edited: match (keep_edited, replace_edited) {
                (true, _) => wheel_proto::OnEdited::Keep,
                (_, true) => wheel_proto::OnEdited::Replace,
                _ => wheel_proto::OnEdited::Ask,
            },
        },
        BuiltinCommand::Remove { name } => ClientMsg::BuiltinRemove {
            req: Some(req),
            name,
        },
    };
    match conn.call(msg, req).await? {
        ServerMsg::Builtins { builtins, .. } if json => {
            println!(
                "{}",
                serde_json::to_string_pretty(&builtins).map_err(other)?
            );
            Ok(())
        }
        ServerMsg::Builtins { builtins, .. } => {
            print_builtins(&builtins);
            Ok(())
        }
        ServerMsg::BuiltinEdited { name, edited, .. } => {
            for file in &edited {
                print!("{}", file.diff);
            }
            Err(Fail::Other(format!(
                "{name} has {} edited file{}; run again with --keep-edited or --replace-edited",
                edited.len(),
                if edited.len() == 1 { "" } else { "s" }
            )))
        }
        other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
    }
}

/// Ask the daemon for every setting as it resolves for `space`, or write one first.
async fn settings(
    conn: &mut Conn,
    msg: impl FnOnce(u64) -> ClientMsg,
) -> Result<Vec<SettingInfo>, Fail> {
    let req = conn.req();
    match conn.call(msg(req), req).await? {
        ServerMsg::Settings { settings, .. } => Ok(settings),
        other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
    }
}

async fn preset(conn: &mut Conn, command: PresetCommand) -> Result<(), Fail> {
    let (action, area, name, json) = match command {
        PresetCommand::Ls { json } => (PresetAction::Ls, None, String::new(), json),
        PresetCommand::Save { area, name } => (PresetAction::Save, Some(area), name, false),
        PresetCommand::Use { area, name } => (PresetAction::Use, Some(area), name, false),
        PresetCommand::Rm { area, name } => (PresetAction::Rm, Some(area), name, false),
    };
    let area = match area.as_deref() {
        None => None,
        Some("terminal") => Some(PresetArea::Terminal),
        Some("chat") => Some(PresetArea::Chat),
        Some("interface") => Some(PresetArea::Interface),
        Some(other) => return Err(Fail::Other(format!("no preset area {other}: terminal, chat or interface"))),
    };
    let req = conn.req();
    let presets = match conn.call(ClientMsg::Preset { req: Some(req), action, area, name }, req).await? {
        ServerMsg::Presets { presets, .. } => presets,
        other => return Err(Fail::Other(format!("unexpected reply {other:?}"))),
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&presets).map_err(other)?);
    } else {
        for p in presets {
            let area = match p.area {
                PresetArea::Terminal => "terminal",
                PresetArea::Chat => "chat",
                PresetArea::Interface => "interface",
            };
            println!("{} {area:<9} {}", if p.current { "*" } else { " " }, p.name);
        }
    }
    Ok(())
}

/// One setting for a person to read: the value in force, and which wheel.toml it came from, so a
/// value that is not the one they expected says where to go and change it.
fn print_setting(s: &SettingInfo) {
    let origin = match s.origin {
        SettingOrigin::Project => "this project's wheel.toml",
        SettingOrigin::Machine => "this machine's wheel.toml",
        SettingOrigin::Default => "wheel's default",
    };
    println!("{} = {}   ({origin})", s.key, s.value);
    println!("  {}", s.help);
    // What removing the project's value would bring back.
    if let (SettingOrigin::Project, Some(machine)) = (s.origin, &s.machine) {
        println!("  this machine's: {machine}");
    }
    if s.origin != SettingOrigin::Default {
        println!("  default: {}", s.default);
    }
    // A file wheel could not use is why the value above is not the one the person wrote, so it is
    // printed beside the value rather than left in the daemon's log.
    if let Some(problem) = &s.problem {
        println!("  problem: {problem}");
    }
}

async fn config_ls(conn: &mut Conn, space: Option<String>, json: bool) -> Result<(), Fail> {
    let all = settings(conn, |req| ClientMsg::SettingsLs {
        req: Some(req),
        space,
    })
    .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&all).map_err(other)?);
        return Ok(());
    }
    for s in &all {
        print_setting(s);
    }
    Ok(())
}

/// `config path`: where the machine's `wheel.toml` and the space's are, as the daemon sees them.
async fn config_path(conn: &mut Conn, space: Option<String>, json: bool) -> Result<(), Fail> {
    let all = settings(conn, |req| ClientMsg::SettingsLs {
        req: Some(req),
        space,
    })
    .await?;
    let first = all.first();
    let machine = first.map(|s| s.machine_file.clone()).unwrap_or_default();
    let project = first.and_then(|s| s.project_file.clone());
    if json {
        let record = serde_json::json!({ "machine": machine, "project": project });
        println!("{}", serde_json::to_string_pretty(&record).map_err(other)?);
        return Ok(());
    }
    println!("machine: {machine}");
    match project {
        Some(project) => println!("project: {project}"),
        None => println!("project: none (no space)"),
    }
    Ok(())
}

/// `config homes`: the daemon's candidate home folders for an agent and each one's state.
async fn config_homes(
    conn: &mut Conn,
    agent: String,
    path: Option<String>,
    json: bool,
) -> Result<(), Fail> {
    let req = conn.req();
    let ServerMsg::AgentHomes {
        homes,
        checked,
        error,
        ..
    } = conn
        .call(
            ClientMsg::AgentHomes {
                req: Some(req),
                agent,
                path,
            },
            req,
        )
        .await?
    else {
        return Err(Fail::Other("unexpected reply to agent_homes".into()));
    };
    if let Some(error) = error {
        return Err(Fail::Daemon(error));
    }
    if json {
        let record = serde_json::json!({ "homes": homes, "checked": checked });
        println!("{}", serde_json::to_string_pretty(&record).map_err(other)?);
        return Ok(());
    }
    let state = |h: &wheel_proto::AgentHome| {
        serde_json::to_value(h.state)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default()
    };
    for home in &homes {
        println!("{}  {}", state(home), home.path);
    }
    if let Some(checked) = &checked {
        println!("checked: {}  {}", state(checked), checked.path);
    }
    Ok(())
}

/// One setting's value on stdout and nothing else, so `$(wheel config get <key>)` is the value.
async fn config_get(
    conn: &mut Conn,
    key: String,
    space: Option<String>,
    json: bool,
) -> Result<(), Fail> {
    let all = settings(conn, |req| ClientMsg::SettingsLs {
        req: Some(req),
        space,
    })
    .await?;
    let Some(s) = all.iter().find(|s| s.key == key) else {
        let known: Vec<&str> = all.iter().map(|s| s.key.as_str()).collect();
        return Err(Fail::Daemon(format!(
            "no setting {key}. Wheel's settings are: {}",
            known.join(", ")
        )));
    };
    if json {
        println!("{}", serde_json::to_string_pretty(s).map_err(other)?);
    } else {
        println!("{}", s.value);
    }
    Ok(())
}

async fn config_set(
    conn: &mut Conn,
    key: String,
    value: String,
    space: Option<String>,
    machine: bool,
    json: bool,
) -> Result<(), Fail> {
    let all = settings(conn, |req| ClientMsg::SettingSet {
        req: Some(req),
        key: key.clone(),
        value,
        space,
        machine,
    })
    .await?;
    print_changed(&key, &all, json)
}

async fn config_unset(
    conn: &mut Conn,
    key: String,
    space: Option<String>,
    machine: bool,
    json: bool,
) -> Result<(), Fail> {
    let all = settings(conn, |req| ClientMsg::SettingUnset {
        req: Some(req),
        key: key.clone(),
        space,
        machine,
    })
    .await?;
    print_changed(&key, &all, json)
}

/// After a write or a removal: the settings as JSON, or the one changed.
fn print_changed(key: &str, all: &[SettingInfo], json: bool) -> Result<(), Fail> {
    if json {
        println!("{}", serde_json::to_string_pretty(&all).map_err(other)?);
        return Ok(());
    }
    // The one that was written, as it now resolves: a project write under a machine value still
    // wins, and a machine write under a project value does not, which this is how you see. The
    // daemon refuses a key it does not have and answers with every key it does, so a reply missing
    // the key it just wrote is a daemon that disagrees with this build about what settings are —
    // which is worth saying, not worth printing the whole list over.
    let Some(s) = all.iter().find(|s| s.key == key) else {
        return Err(Fail::Other(format!(
            "the daemon changed {key} and then reported {} settings without it",
            all.len()
        )));
    };
    print_setting(s);
    Ok(())
}

/// Print one plugin's panes and agent actions with their text.
async fn plugin_help(conn: &mut Conn, plugin: String, space: Option<String>, json: bool) -> Result<(), Fail> {
    let req = conn.req();
    let ServerMsg::PluginHelp { help, .. } = conn
        .call(ClientMsg::PluginHelp { req: Some(req), plugin, space, pane: calling_pane(), dir: None }, req)
        .await?
    else {
        return Err(Fail::Other("unexpected reply to plugin_help".into()));
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&help).map_err(other)?);
        return Ok(());
    }
    println!("{}", help.id);
    // A text may span lines; indent the rest so none reads as a plugin of its own.
    let indent = |text: &str| text.trim().replace('\n', "\n    ");
    for pane in &help.panes {
        println!("  pane {}: {}", pane.id, indent(pane.description.as_deref().unwrap_or(&pane.title)));
    }
    if !help.panes.is_empty() {
        println!("  read what an open pane shows: wheel pane data <pane id>");
    }
    for action in &help.actions {
        println!("  action {}.{}: {}", help.id, action.name, indent(action.help.as_deref().unwrap_or("(no help text)")));
    }
    if let Some(why) = &help.backend_error {
        println!("  backend did not start, so the action texts are missing: {}", indent(why));
    }
    Ok(())
}

/// Print the card for `address` and the plugin that gave it.
async fn link_preview(conn: &mut Conn, address: String, space: Option<String>, json: bool) -> Result<(), Fail> {
    let req = conn.req();
    // The pane says the directory, unless a space was named.
    let pane = if space.is_none() { calling_pane() } else { None };
    let space = default_space(conn, space).await?;
    let ServerMsg::LinkPreview { provider, card, .. } = conn
        // A provider's backend may have to start, and may take its whole action time.
        .call_within(ClientMsg::LinkPreview { req: Some(req), address, space, pane, dir: None }, req, Duration::from_secs(60))
        .await?
    else {
        return Err(Fail::Other("unexpected reply to link_preview".into()));
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({ "provider": provider, "card": card })).map_err(other)?);
        return Ok(());
    }
    let (Some(provider), Some(card)) = (provider, card) else {
        println!("no preview");
        return Ok(());
    };
    println!("{} ({provider})", card.title);
    for line in card.subtitle.iter().chain(&card.lines).chain(&card.body) {
        println!("  {line}");
    }
    for badge in &card.badges {
        println!("  [{}]", badge.text);
    }
    Ok(())
}

/// Print the plugin packages a space can use, each with its panes.
async fn plugin_ls(conn: &mut Conn, space: Option<String>, json: bool) -> Result<(), Fail> {
    let req = conn.req();
    let ServerMsg::Plugins { plugins, .. } = conn
        .call(ClientMsg::PluginLs { req: Some(req), space, pane: calling_pane(), dir: None }, req)
        .await?
    else {
        return Err(Fail::Other("unexpected reply to plugin_ls".into()));
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&plugins).map_err(other)?);
        return Ok(());
    }
    for plugin in &plugins {
        println!(
            "{}\t{}\t{}\t{}",
            plugin.id,
            plugin.version,
            match plugin.scope {
                wheel_proto::PluginScope::Project => "project",
                wheel_proto::PluginScope::Machine => "machine",
                wheel_proto::PluginScope::Builtin => "builtin",
            },
            plugin.dir.as_deref().unwrap_or("built-in")
        );
        if let Some(error) = &plugin.error {
            println!("  error: {error}");
        }
        if let Some(backend) = &plugin.backend {
            let state = match backend.state {
                wheel_proto::BackendState::Stopped => "stopped",
                wheel_proto::BackendState::Starting => "starting",
                wheel_proto::BackendState::Running => "running",
                wheel_proto::BackendState::Exited => "exited",
            };
            let transport = match backend.transport {
                wheel_proto::BackendTransport::Stdio => "stdio",
                wheel_proto::BackendTransport::Unix => "unix",
            };
            let pid = backend.pid.map(|p| format!(" pid {p}")).unwrap_or_default();
            match &backend.connect {
                Some(connect) if backend.attach.is_some() => println!("  backend: {state} (attached) {connect}"),
                Some(connect) => println!("  backend: {state} (external) {connect}"),
                None => println!("  backend: {state}{pid} ({transport}) {}", backend.command),
            }
            if !backend.feeds.is_empty() {
                println!("    feeds: {}", backend.feeds.join(", "));
            }
            if !backend.actions.is_empty() {
                println!("    actions: {}", backend.actions.join(", "));
            }
            if let Some(port) = backend.port {
                println!("    pages: 127.0.0.1:{port}");
            }
            if let Some(log) = &backend.log {
                println!("    log: {log}");
            }
            if let Some(error) = &backend.error {
                println!("    error: {error}");
            }
        }
        for pane in &plugin.panes {
            println!("  {}\t{}\t{}", pane.id, pane.title, pane.page.as_ref().unwrap_or(&pane.script));
        }
        for view in &plugin.views {
            println!("  view {}\t{}\t{}\t{}", view.id, view.title, view.icon, view.script);
        }
    }
    Ok(())
}

/// Print a plugin backend's log.
async fn plugin_logs(
    conn: &mut Conn,
    plugin: String,
    space: Option<String>,
    tail: Option<usize>,
) -> Result<(), Fail> {
    let req = conn.req();
    let ServerMsg::PluginLogs { text, .. } = conn
        .call(
            ClientMsg::PluginLogs {
                req: Some(req),
                plugin,
                space,
                tail,
            },
            req,
        )
        .await?
    else {
        return Err(Fail::Other("unexpected reply to plugin_logs".into()));
    };
    print!("{text}");
    Ok(())
}

/// Restart a plugin's backend and print the new process id when `plugin_ls` has it.
async fn plugin_restart(conn: &mut Conn, plugin: String, space: Option<String>) -> Result<(), Fail> {
    let req = conn.req();
    // The reply waits for the new process to answer `initialize`, up to the daemon's 10 s.
    conn.call_within(
        ClientMsg::PluginRestart {
            req: Some(req),
            plugin: plugin.clone(),
            space: space.clone(),
        },
        req,
        Duration::from_secs(30),
    )
    .await?;
    let req = conn.req();
    let pid = match conn.call(ClientMsg::PluginLs { req: Some(req), space, pane: calling_pane(), dir: None }, req).await? {
        ServerMsg::Plugins { plugins, .. } => plugins
            .iter()
            .find(|p| p.id == plugin)
            .and_then(|p| p.backend.as_ref())
            .and_then(|b| b.pid),
        _ => None,
    };
    match pid {
        Some(pid) => println!("restarted {plugin} (pid {pid})"),
        None => println!("restarted {plugin}"),
    }
    Ok(())
}

/// Subscribe to a feed as plugin pane `pane` and print each `feed_update` as one JSON line.
async fn plugin_feed(
    conn: &mut Conn,
    pane: String,
    feed: String,
    params: String,
    count: Option<usize>,
) -> Result<(), Fail> {
    let params: serde_json::Value =
        serde_json::from_str(&params).map_err(|e| Fail::Other(format!("--params is not JSON: {e}")))?;
    let req = conn.req();
    conn.send(&ClientMsg::FeedSubscribe {
        req: Some(req),
        pane: pane.clone(),
        feed: feed.clone(),
        params: params.clone(),
    })
    .await?;
    let mut seen = 0;
    while count.is_none_or(|n| seen < n) {
        let Some(msg) = conn.recv(Duration::from_secs(3600)).await? else {
            continue;
        };
        match &msg {
            ServerMsg::FeedUpdate {
                pane: p, feed: f, ..
            } if *p == pane && *f == feed => {
                // `value: null` decodes to no value; the line says it again.
                let mut line = serde_json::to_value(&msg).map_err(other)?;
                if line.get("value").is_none() && line.get("patch").is_none() {
                    line["value"] = serde_json::Value::Null;
                }
                println!("{line}");
                seen += 1;
            }
            ServerMsg::Error { req: Some(r), message, .. } if *r == req => {
                return Err(Fail::Daemon(message.clone()));
            }
            _ => {}
        }
    }
    let req = conn.req();
    conn.send(&ClientMsg::FeedUnsubscribe {
        req: Some(req),
        pane,
        feed,
        params,
    })
    .await?;
    Ok(())
}

/// Invoke `action` as plugin pane `pane` and print the backend's result as one JSON line.
async fn plugin_action(conn: &mut Conn, pane: String, action: String, args: String) -> Result<(), Fail> {
    let args: serde_json::Value =
        serde_json::from_str(&args).map_err(|e| Fail::Other(format!("the action's arguments are not JSON: {e}")))?;
    let req = conn.req();
    let ServerMsg::PluginAction { result, .. } = conn
        .call(
            ClientMsg::PluginAction {
                req: Some(req),
                pane,
                action,
                args,
            },
            req,
        )
        .await?
    else {
        return Err(Fail::Other("unexpected reply to plugin_action".into()));
    };
    println!("{result}");
    Ok(())
}

/// Print the socket path `wheeld` answers `plugin_stream` with for `stream` in plugin pane `pane`.
async fn plugin_stream(conn: &mut Conn, pane: String, stream: String) -> Result<(), Fail> {
    let req = conn.req();
    let ServerMsg::PluginStream { socket, .. } = conn
        .call(ClientMsg::PluginStream { req: Some(req), pane, stream }, req)
        .await?
    else {
        return Err(Fail::Other("unexpected reply to plugin_stream".into()));
    };
    println!("{socket}");
    Ok(())
}

async fn artifact_ls(
    conn: &mut Conn,
    space: Option<String>,
    json: bool,
) -> Result<(), Fail> {
    let req = conn.req();
    let ServerMsg::Artifacts {
        artifacts,
        resolves,
        ..
    } = conn
        .call(
            ClientMsg::ArtifactLs {
                req: Some(req),
                space,
                pane: calling_pane(),
                dir: None,
            },
            req,
        )
        .await?
    else {
        return Err(Fail::Other("unexpected reply to artifact_ls".into()));
    };
    if json {
        let all = serde_json::json!({ "artifacts": artifacts, "resolves": resolves });
        println!("{}", serde_json::to_string_pretty(&all).map_err(other)?);
        return Ok(());
    }
    if artifacts.is_empty() {
        eprintln!("[no artifacts in any scope]");
        return Ok(());
    }
    for artifact in &artifacts {
        print_artifact(artifact);
    }
    println!("a bare name resolves to:");
    for (name, scope) in &resolves {
        println!("  {name} -> {}", scope.name());
    }
    Ok(())
}

async fn artifact_show(
    conn: &mut Conn,
    name: String,
    scope: Option<ArtifactScope>,
    space: Option<String>,
    json: bool,
) -> Result<(), Fail> {
    let artifact = artifact_of(conn, |req| ClientMsg::ArtifactShow {
        req: Some(req),
        name,
        scope,
        space,
        pane: calling_pane(),
    })
    .await?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&artifact).map_err(other)?
        );
    } else {
        print_artifact(&artifact);
    }
    Ok(())
}

/// One pane's refresh runner for a person to read: what it runs where, how many runs it has made,
/// and what the last one did — the exit status and the tail of its error output, so a failing
/// refresh is diagnosable without reproducing it.
fn print_refresh(r: &wheel_proto::RefreshInfo) {
    println!("{} {} {} — {}", r.pane, r.scope.name(), r.name, r.command);
    match r.timer {
        TimerState::Ticking => println!(
            "  on open, on demand and every {}s",
            r.every.unwrap_or_default()
        ),
        TimerState::BackingOff => println!(
            "  on open and on demand; every {}s asked, but the last runs failed the same way, so the timer waits {}s between runs until one works",
            r.every.unwrap_or_default(),
            r.backoff_secs.unwrap_or_default()
        ),
        TimerState::Idle => println!(
            "  on open and on demand; the timer is skipping every tick — the entry asks for no command or no interval"
        ),
        TimerState::Stopped => println!(
            "  on open and on demand; this pane's timer is gone until the pane shows the artifact again"
        ),
        // An entry that gained `every` after the pane opened gets its timer at the next open, as
        // one that gained a `command` does.
        TimerState::Off => match r.every {
            Some(secs) => {
                println!("  on open and on demand; every {secs}s starts when the pane next shows it")
            }
            None => println!("  on open and on demand"),
        },
    }
    println!("  in {}", r.cwd);
    println!("  writes {}", r.data_dir);
    println!("  runs: {}", r.runs);
    let Some(last) = &r.last else {
        println!("  no run has finished yet");
        return;
    };
    match (last.exit, &last.error) {
        (Some(code), _) => println!(
            "  last run at {}: exit {code} in {}ms",
            last.started_ms, last.duration_ms
        ),
        (None, Some(why)) => println!(
            "  last run at {}: did not run — {why} ({}ms)",
            last.started_ms, last.duration_ms
        ),
        (None, None) => println!("  last run at {}: no result", last.started_ms),
    }
    for line in last.stderr_tail.lines() {
        println!("  stderr: {line}");
    }
}

/// Run a pane's refresh now. Exits non-zero when the run failed, so a check reads fresh data or
/// knows it did not.
async fn artifact_refresh(
    conn: &mut Conn,
    pane: String,
    json: bool,
    timeout: f64,
) -> Result<(), Fail> {
    let req = conn.req();
    eprintln!("[refreshing {pane}]");
    let reply = conn
        .call_within(
            ClientMsg::ArtifactRefresh {
                req: Some(req),
                pane: pane.clone(),
            },
            req,
            Duration::from_secs_f64(timeout),
        )
        .await?;
    let ServerMsg::Refresh { refresh, .. } = reply else {
        return Err(Fail::Other("unexpected reply to artifact_refresh".into()));
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&refresh).map_err(other)?);
    } else {
        print_refresh(&refresh);
    }
    match &refresh.last {
        Some(run) if run.ok() => Ok(()),
        Some(run) => Err(Fail::Other(format!(
            "{pane}'s refresh failed: {}",
            match (run.exit, &run.error) {
                (Some(code), _) => format!("exit {code}"),
                (None, Some(why)) => why.clone(),
                (None, None) => "no result".into(),
            }
        ))),
        None => Err(Fail::Other(format!("{pane}'s refresh recorded no run"))),
    }
}

/// The plugin, scope and scope id a `wheel store` command names, its id defaulted from where
/// the command runs.
async fn store_at(conn: &mut Conn, at: StoreAt) -> Result<(String, wheel_proto::StoreScope, Option<String>), Fail> {
    use wheel_proto::StoreScope;
    let scope = match at.scope {
        StoreScopeArg::Pane => StoreScope::Pane,
        StoreScopeArg::Space => StoreScope::Space,
        StoreScopeArg::Folder => StoreScope::Folder,
        StoreScopeArg::Plugin => StoreScope::Plugin,
    };
    let id = match (scope, at.id) {
        (_, Some(id)) => Some(id),
        (StoreScope::Plugin, None) => None,
        (StoreScope::Pane, None) => Some(
            std::env::var("WHEEL_PANE").map_err(|_| Fail::Other("store --scope pane needs --id outside a pane".into()))?,
        ),
        (StoreScope::Space, None) => Some(
            default_space(conn, None)
                .await?
                .ok_or_else(|| Fail::Other("store --scope space needs --id outside a space".into()))?,
        ),
        (StoreScope::Folder, None) => Some(
            std::env::current_dir()
                .map_err(|e| Fail::Other(format!("cannot read the current folder: {e}")))?
                .to_string_lossy()
                .into_owned(),
        ),
    };
    Ok((at.plugin, scope, id))
}

/// `wheel store`: see [`StoreCommand`].
async fn store(conn: &mut Conn, command: StoreCommand) -> Result<(), Fail> {
    let req = conn.req();
    match command {
        StoreCommand::Put { at, key, value, secret, delete_after } => {
            let value: serde_json::Value = serde_json::from_str(&value)
                .map_err(|e| Fail::Other(format!("the value is not JSON ({e}); quote text as '\"text\"'")))?;
            let (plugin, scope, scope_id) = store_at(conn, at).await?;
            conn.call(
                ClientMsg::StorePut { req: Some(req), plugin, scope, scope_id, key, value, secret, delete_after_secs: delete_after },
                req,
            )
            .await?;
            Ok(())
        }
        StoreCommand::Get { at, key } => {
            let (plugin, scope, scope_id) = store_at(conn, at).await?;
            let ServerMsg::StoreValue { entry, .. } = conn
                .call(ClientMsg::StoreGet { req: Some(req), plugin, scope, scope_id, key: key.clone() }, req)
                .await?
            else {
                return Err(Fail::Other("unexpected reply to store_get".into()));
            };
            let entry = entry.ok_or_else(|| Fail::Other(format!("{key} is not stored")))?;
            if entry.secret {
                eprintln!("{key} is secret: its value is withheld");
            }
            println!("{}", entry.value);
            Ok(())
        }
        StoreCommand::List { at, prefix, limit, cursor, json } => {
            let (plugin, scope, scope_id) = store_at(conn, at).await?;
            let ServerMsg::StoreValues { entries, cursor, .. } = conn
                .call(ClientMsg::StoreList { req: Some(req), plugin, scope, scope_id, prefix, limit, cursor }, req)
                .await?
            else {
                return Err(Fail::Other("unexpected reply to store_list".into()));
            };
            if json {
                let page = serde_json::json!({ "entries": entries, "cursor": cursor });
                println!("{}", serde_json::to_string_pretty(&page).map_err(other)?);
            } else {
                for entry in &entries {
                    println!("{}\t{}", entry.key, entry.value);
                }
                if let Some(cursor) = cursor {
                    eprintln!("next: {cursor}");
                }
            }
            Ok(())
        }
        StoreCommand::Delete { at, key } => {
            let (plugin, scope, scope_id) = store_at(conn, at).await?;
            let ServerMsg::StoreDeleted { deleted, .. } = conn
                .call(ClientMsg::StoreDelete { req: Some(req), plugin, scope, scope_id, key: key.clone() }, req)
                .await?
            else {
                return Err(Fail::Other("unexpected reply to store_delete".into()));
            };
            if deleted { Ok(()) } else { Err(Fail::Other(format!("{key} is not stored"))) }
        }
        StoreCommand::Usage { plugin, json } => {
            let ServerMsg::StoreUsage { rows, .. } =
                conn.call(ClientMsg::StoreUsage { req: Some(req), plugin }, req).await?
            else {
                return Err(Fail::Other("unexpected reply to store_usage".into()));
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&rows).map_err(other)?);
            } else {
                for r in &rows {
                    println!("{}\t{}\t{}\t{} values\t{} bytes", r.plugin, r.scope.as_str(), r.scope_id, r.values, r.bytes);
                }
            }
            Ok(())
        }
    }
}

/// Print a web pane's stored page values; see `ArtifactCommand::State`.
async fn artifact_state(
    conn: &mut Conn,
    pane: String,
    key: Option<String>,
    wait: bool,
    timeout: f64,
) -> Result<(), Fail> {
    let req = conn.req();
    let wait_ms = wait.then_some((timeout * 1000.0) as u64);
    let reply = conn
        .call_within(
            ClientMsg::ArtifactState {
                req: Some(req),
                pane,
                key: key.clone(),
                wait_ms,
            },
            req,
            Duration::from_secs_f64(timeout) + Duration::from_secs(10),
        )
        .await?;
    let ServerMsg::PageState {
        values, timed_out, ..
    } = reply
    else {
        return Err(Fail::Other("unexpected reply to artifact_state".into()));
    };
    match key {
        Some(key) => match values.get(&key) {
            Some(value) => {
                println!("{value}");
                Ok(())
            }
            None if timed_out => Err(Fail::Timeout(format!("{key} was not written in time"))),
            None => Err(Fail::Other(format!("{key} is not stored"))),
        },
        None => {
            println!("{}", serde_json::to_string_pretty(&values).map_err(other)?);
            Ok(())
        }
    }
}

/// Print the page files' folder and the files that differ from the built-in copy, or update them.
async fn page_files(conn: &mut Conn, update: bool) -> Result<(), Fail> {
    let req = conn.req();
    match conn.call(ClientMsg::PageFiles { req: Some(req), update }, req).await? {
        ServerMsg::PageFiles { files, .. } => {
            println!("{}", files.dir);
            let state = if update { "updated" } else { "differs from the built-in copy" };
            for file in &files.files {
                println!("  {state}: {file}");
            }
            if let Some(kept) = files.replaced {
                println!("  the replaced copies are in {kept}");
            }
            Ok(())
        }
        other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
    }
}

/// Push one JSON value into a web pane's page; see `ArtifactCommand::Data`.
async fn artifact_data(conn: &mut Conn, pane: String, file: String) -> Result<(), Fail> {
    let text = if file == "-" {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text).map_err(other)?;
        text
    } else {
        std::fs::read_to_string(&file).map_err(|e| Fail::Other(format!("{file}: {e}")))?
    };
    // A markdown file is sent as the one string it is; anything else must be one JSON value.
    let value: serde_json::Value = if file.to_ascii_lowercase().ends_with(".md") {
        serde_json::Value::String(text)
    } else {
        serde_json::from_str(&text)
            .map_err(|e| Fail::Other(format!("the input is not one JSON value: {e}")))?
    };
    let req = conn.req();
    conn.call(
        ClientMsg::ArtifactData {
            req: Some(req),
            pane,
            value,
        },
        req,
    )
    .await?;
    Ok(())
}

/// Refuse, for a `--server` that names another machine, a folder or file of that machine's that is
/// not absolute: this command's directory means nothing there. Every argument wheeld reads or writes
/// a file by belongs here; one this command reads or writes itself (`pane render`'s output) does not.
fn refuse_relative(command: &Command, server: &str) -> Result<(), Fail> {
    // Whether wheeld reads a leading `~` there as its user's home.
    const HOME: bool = true;
    let path = |p: &std::path::Path| p.display().to_string();
    let mut given: Vec<(&str, String, bool)> = Vec::new();
    match command {
        Command::Space(SpaceCommand::New { dir: Some(dir), .. }) => given.push(("space new --dir", path(dir), !HOME)),
        Command::Space(SpaceCommand::Browse { path: Some(dir), .. }) => given.push(("space browse", dir.clone(), HOME)),
        Command::Term(TermCommand::Open { cwd: Some(cwd), .. }) => given.push(("term open --cwd", cwd.clone(), !HOME)),
        Command::Pane(PaneCommand::Open { files_dir, file, .. }) => {
            given.extend(files_dir.clone().map(|d| ("pane open --dir", d, HOME)));
            given.extend(file.clone().map(|f| ("pane open --file", f, HOME)));
        }
        Command::Pane(PaneCommand::Kind { dir, file, .. }) => {
            given.extend(dir.clone().map(|d| ("pane kind --dir", d, HOME)));
            given.extend(file.clone().map(|f| ("pane kind --file", f, HOME)));
        }
        Command::Pane(PaneCommand::Start { dir: Some(dir), .. }) => given.push(("pane start --dir", dir.clone(), !HOME)),
        Command::Pane(PaneCommand::Shot { out, .. }) => given.push(("pane shot", path(out), !HOME)),
        Command::Pane(PaneCommand::Record { out, .. }) => given.push(("pane record", path(out), !HOME)),
        Command::Pane(PaneCommand::Observe { shot: Some(out), .. }) => {
            given.push(("pane observe --shot", path(out.as_ref()), !HOME))
        }
        Command::Artifact(ArtifactCommand::New { path: folder, files, .. }) => {
            given.extend(folder.as_deref().map(|p| ("artifact new --path", path(p), !HOME)));
            given.extend(files.iter().map(|f| ("artifact new", path(f), !HOME)));
        }
        Command::Artifact(ArtifactCommand::Add { path: page, .. }) => given.push(("artifact add", path(page), !HOME)),
        Command::File(FileCommand::Peek { path, cwd, .. } | FileCommand::Image { path, cwd, .. }) => match cwd {
            // wheeld reads a relative path against `--cwd`.
            Some(cwd) => given.push(("file --cwd", cwd.clone(), HOME)),
            None => given.push(("file", path.clone(), HOME)),
        },
        Command::Config(ConfigCommand::Homes { path: Some(dir), .. }) if !dir.trim().is_empty() => {
            given.push(("config homes --path", dir.clone(), HOME))
        }
        Command::Store(
            StoreCommand::Put { at, .. }
            | StoreCommand::Get { at, .. }
            | StoreCommand::List { at, .. }
            | StoreCommand::Delete { at, .. },
        ) if matches!(at.scope, StoreScopeArg::Folder) => match &at.id {
            Some(folder) => given.push(("store --id", folder.clone(), !HOME)),
            None => {
                return Err(Fail::Other(format!(
                    "store --scope folder: --server {server} names another machine; give --id with the absolute path of a folder on it"
                )))
            }
        },
        _ => {}
    }
    for (option, value, home) in given {
        if !(std::path::Path::new(&value).is_absolute() || (home && value.starts_with('~'))) {
            return Err(Fail::Other(format!(
                "{option} {value}: --server {server} names another machine; give an absolute path on it"
            )));
        }
    }
    Ok(())
}

/// The daemon resolves nothing against this command's directory, so send it absolute paths.
fn absolute(path: &std::path::Path) -> Result<String, Fail> {
    Ok(std::fs::canonicalize(path)
        .map_err(|e| Fail::Other(format!("{}: {e}", path.display())))?
        .to_string_lossy()
        .into_owned())
}

async fn space_new(
    conn: &mut Conn,
    dir: Option<PathBuf>,
    name: Option<String>,
    focus: bool,
    pane: Option<String>,
    session: Option<String>,
    remote: bool,
) -> Result<(), Fail> {
    let cwd = match dir {
        // wheeld there resolves it; this machine's links are not that one's.
        Some(dir) if remote => Some(dir.display().to_string()),
        dir => dir.as_deref().map(absolute).transpose()?,
    };
    create(conn, |req| ClientMsg::SpaceCreate {
        req: Some(req),
        cwd,
        name,
        focus,
        pane,
        session,
    })
    .await
}

async fn dir_recent(conn: &mut Conn, json: bool) -> Result<(), Fail> {
    let req = conn.req();
    let msg = ClientMsg::DirRecent { req: Some(req) };
    let ServerMsg::DirRecent { dirs, .. } = conn.call(msg, req).await? else {
        return Err(Fail::Other("unexpected reply to dir_recent".into()));
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&dirs).map_err(other)?);
        return Ok(());
    }
    if dirs.is_empty() {
        eprintln!("[no space has been made yet]");
    }
    for d in &dirs {
        println!("{}  (opened at {})", d.dir, d.opened_ms);
    }
    Ok(())
}

/// One `dir_list` call: the expanded path and its subfolders, or the daemon's reason it has none.
async fn dir_list(
    conn: &mut Conn,
    path: String,
) -> Result<(String, Vec<DirEntry>, Option<String>), Fail> {
    let req = conn.req();
    let msg = ClientMsg::DirList {
        req: Some(req),
        path,
    };
    let ServerMsg::DirList {
        path, dirs, error, ..
    } = conn.call(msg, req).await?
    else {
        return Err(Fail::Other("unexpected reply to dir_list".into()));
    };
    Ok((path, dirs, error))
}

fn print_dirs(dirs: &[DirEntry], indent: &str) {
    for d in dirs {
        println!("{indent}{}", d.path);
    }
}

async fn space_browse(conn: &mut Conn, path: Option<String>, json: bool) -> Result<(), Fail> {
    if let Some(path) = path {
        let (path, dirs, error) = dir_list(conn, path).await?;
        if let Some(error) = error {
            return Err(Fail::Other(error));
        }
        if json {
            let listing = serde_json::json!({ "path": path, "dirs": dirs });
            println!("{}", serde_json::to_string_pretty(&listing).map_err(other)?);
        } else {
            print_dirs(&dirs, "");
        }
        return Ok(());
    }
    let req = conn.req();
    let ServerMsg::DirRoots { roots, .. } = conn
        .call(ClientMsg::DirRoots { req: Some(req) }, req)
        .await?
    else {
        return Err(Fail::Other("unexpected reply to dir_roots".into()));
    };
    let mut listings: Vec<(String, Vec<DirEntry>)> = Vec::new();
    for root in roots {
        // A root the daemon says is gone or unreadable is reported; the others still list. A
        // failed call is not that, and ends the command.
        match dir_list(conn, root.clone()).await? {
            (path, dirs, None) => listings.push((path, dirs)),
            (_, _, Some(error)) => eprintln!("{root}: {error}"),
        }
    }
    if json {
        let listings: Vec<_> = listings
            .iter()
            .map(|(path, dirs)| serde_json::json!({ "path": path, "dirs": dirs }))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&listings).map_err(other)?
        );
        return Ok(());
    }
    for (path, dirs) in listings {
        println!("{path}");
        print_dirs(&dirs, "  ");
    }
    Ok(())
}

async fn space(conn: &mut Conn, command: SpaceCommand, remote: bool) -> Result<(), Fail> {
    match command {
        SpaceCommand::Ls { json } => space_ls(conn, json).await,
        SpaceCommand::Status => space_status(conn).await,
        SpaceCommand::New {
            dir,
            name,
            focus,
            pane,
            session,
        } => space_new(conn, dir, name, focus, pane, session, remote).await,
        SpaceCommand::Recent { json } => dir_recent(conn, json).await,
        SpaceCommand::Browse { path, json } => space_browse(conn, path, json).await,
        SpaceCommand::Close { id } => {
            simple(conn, |req| ClientMsg::SpaceClose {
                req: Some(req),
                id,
                if_empty: false,
            })
            .await
        }
        SpaceCommand::Focus { id } => {
            simple(conn, |req| ClientMsg::Focus {
                req: Some(req),
                space: Some(id),
                pane: None,
            })
            .await
        }
        SpaceCommand::Equalize { space } => {
            let id = resolve_space(conn, &space).await?;
            simple(conn, |req| ClientMsg::SpaceEqualize {
                req: Some(req),
                space: id,
            })
            .await
        }
        SpaceCommand::Rename { space, name } => {
            let id = resolve_space(conn, &space).await?;
            simple(conn, |req| ClientMsg::SpaceRename {
                req: Some(req),
                space: id,
                name,
            })
            .await
        }
        SpaceCommand::Ps { space, json } => {
            let id = resolve_space(conn, &space).await?;
            let req = conn.req();
            let msg = ClientMsg::SpaceProcs {
                req: Some(req),
                space: id,
            };
            let ServerMsg::Procs { procs, .. } = conn.call(msg, req).await? else {
                return Err(Fail::Other("unexpected reply to space_procs".into()));
            };
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&procs).unwrap_or_default()
                );
            } else {
                println!("PID\tPPID\tPANE\tAGENT\tCPU%\tMEM_MB\tAGE_S\tHOW\tCOMMAND");
                for p in &procs {
                    let how = match (&p.detached, &p.how) {
                        (Some(why), _) => format!("detached: {why}"),
                        (None, Some(how)) => how.clone(),
                        (None, None) => "-".into(),
                    };
                    println!(
                        "{}\t{}\t{}\t{}\t{:.1}\t{}\t{}\t{}\t{}",
                        p.pid,
                        p.ppid,
                        p.pane.as_deref().unwrap_or("-"),
                        p.agent.as_deref().unwrap_or("-"),
                        p.cpu,
                        p.mem_kb / 1024,
                        p.age_secs,
                        how,
                        p.name
                    );
                }
            }
            Ok(())
        }
        SpaceCommand::Kill { space, pid, force } => {
            let id = resolve_space(conn, &space).await?;
            simple(conn, |req| ClientMsg::ProcStop {
                req: Some(req),
                space: id,
                pid,
                force,
            })
            .await
        }
        SpaceCommand::Move { space, to } => {
            window_call(conn, wheel_proto::WindowCommand::SpaceMove { space, to }).await?;
            Ok(())
        }
    }
}

async fn client(conn: &mut Conn, command: ClientCommand) -> Result<(), Fail> {
    let ClientCommand::Ls { json } = command;
    let req = conn.req();
    let ServerMsg::Clients { clients, .. } = conn
        .call(ClientMsg::ClientLs { req: Some(req) }, req)
        .await?
    else {
        return Err(Fail::Other("unexpected reply to client_ls".into()));
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&clients).map_err(other)?);
        return Ok(());
    }
    for c in &clients {
        println!("{}  {}", c.client, c.connection);
        for w in &c.windows {
            println!(
                "  window {}  session {}  space {}  pane {}",
                w.window,
                w.session.as_deref().unwrap_or("-"),
                w.space.as_deref().unwrap_or("-"),
                w.pane.as_deref().unwrap_or("-"),
            );
        }
    }
    if clients.is_empty() {
        eprintln!("[no client has reported a view]");
    }
    Ok(())
}

async fn session(conn: &mut Conn, command: SessionCommand) -> Result<(), Fail> {
    match command {
        SessionCommand::Ls { json } => {
            let req = conn.req();
            let ServerMsg::Status {
                sessions, spaces, ..
            } = conn.call(ClientMsg::Status { req: Some(req) }, req).await?
            else {
                return Err(Fail::Other("unexpected reply to status".into()));
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&sessions).map_err(other)?);
                return Ok(());
            }
            for s in &sessions {
                let names: Vec<_> = s
                    .spaces
                    .iter()
                    .map(|id| match spaces.iter().find(|x| x.id == *id) {
                        Some(x) => format!("{} ({id})", x.name),
                        None => id.clone(),
                    })
                    .collect();
                println!("{}  {}  [{}]", s.id, s.name, names.join(", "));
            }
            Ok(())
        }
        SessionCommand::New { name } => {
            create(conn, |req| ClientMsg::SessionNew {
                dir: None,
                req: Some(req),
                name,
            })
            .await
        }
        SessionCommand::Rename { session, name } => {
            simple(conn, |req| ClientMsg::SessionRename {
                req: Some(req),
                session,
                name,
            })
            .await
        }
        SessionCommand::Close { session } => {
            simple(conn, |req| ClientMsg::SessionClose {
                req: Some(req),
                session,
            })
            .await
        }
        SessionCommand::Reorder { session, index } => {
            simple(conn, |req| ClientMsg::SessionReorder {
                req: Some(req),
                session,
                index,
            })
            .await
        }
        SessionCommand::Move {
            space,
            session,
            index,
        } => {
            let space = resolve_space(conn, &space).await?;
            simple(conn, |req| ClientMsg::SessionMove {
                req: Some(req),
                space,
                session,
                index,
            })
            .await
        }
    }
}

/// The id of the space named by `text`, an id or a name; says which names it could have meant.
/// No match or several fail as a refusal (exit 6), the same as an unknown id wheeld refuses.
async fn resolve_space(conn: &mut Conn, text: &str) -> Result<String, Fail> {
    let req = conn.req();
    let ServerMsg::Status { spaces, .. } =
        conn.call(ClientMsg::Status { req: Some(req) }, req).await?
    else {
        return Err(Fail::Other("unexpected reply to status".into()));
    };
    if spaces.iter().any(|s| s.id == text) {
        return Ok(text.to_string());
    }
    let named: Vec<_> = spaces.iter().filter(|s| s.name == text).collect();
    match named.as_slice() {
        [one] => Ok(one.id.clone()),
        [] => Err(Fail::Daemon(format!(
            "no space {text}; the spaces are {}",
            spaces
                .iter()
                .map(|s| format!("{} ({})", s.name, s.id))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
        many => Err(Fail::Daemon(format!(
            "{} spaces are named {text}; use one of their ids: {}",
            many.len(),
            many.iter()
                .map(|s| s.id.clone())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// Run a window command on the Mac app, through the daemon, and return what it answered.
async fn window_call(
    conn: &mut Conn,
    command: wheel_proto::WindowCommand,
) -> Result<serde_json::Value, Fail> {
    let req = conn.req();
    match conn
        .call(
            ClientMsg::Window {
                req: Some(req),
                command,
            },
            req,
        )
        .await?
    {
        ServerMsg::WindowReply { data, .. } => Ok(data),
        _ => Err(Fail::Other("unexpected reply to window".into())),
    }
}

async fn window(conn: &mut Conn, command: WindowCommands) -> Result<(), Fail> {
    use wheel_proto::WindowCommand as W;
    match command {
        WindowCommands::Ls { json } => {
            let data = window_call(conn, W::Ls).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&data).map_err(other)?);
                return Ok(());
            }
            let names = |spaces: &serde_json::Value| -> String {
                spaces
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|s| {
                                format!(
                                    "{} ({})",
                                    s["name"].as_str().unwrap_or("?"),
                                    s["id"].as_str().unwrap_or("?")
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default()
            };
            for w in data["windows"].as_array().cloned().unwrap_or_default() {
                let count = w["spaces"].as_array().map_or(0, Vec::len);
                println!(
                    "{}  {}  {} {}: {}",
                    w["id"].as_str().unwrap_or("?"),
                    w["title"].as_str().unwrap_or("?"),
                    count,
                    if count == 1 { "space" } else { "spaces" },
                    names(&w["spaces"])
                );
            }
            println!("background: {}", names(&data["background"]));
            for l in data["little"].as_array().cloned().unwrap_or_default() {
                println!(
                    "little {}  {} ({})  owner: {}",
                    l["id"].as_str().unwrap_or("?"),
                    l["space"]["name"].as_str().unwrap_or("?"),
                    l["space"]["id"].as_str().unwrap_or("?"),
                    l["owner"].as_str().unwrap_or("none")
                );
            }
            Ok(())
        }
        WindowCommands::New { name, space } => {
            let data = window_call(conn, W::New { name, space }).await?;
            println!("{}", data["window"].as_str().unwrap_or_default());
            Ok(())
        }
        WindowCommands::Rename { window, name } => {
            window_call(conn, W::Rename { window, name }).await?;
            Ok(())
        }
        WindowCommands::Close { window } => {
            window_call(conn, W::Close { window }).await?;
            Ok(())
        }
    }
}

/// Every pane in tab order.
async fn pane_ls(conn: &mut Conn, as_json: bool) -> Result<(), Fail> {
    use wheel_proto::PaneSite;
    type Row = (String, String, Option<String>, Option<String>, Option<String>);
    fn walk(node: &wheel_proto::Node, out: &mut Vec<Row>) {
        match node {
            wheel_proto::Node::Pane { id, kind, name, title, .. } => {
                let kind = serde_json::to_value(kind)
                    .ok()
                    .and_then(|v| v["kind"].as_str().map(str::to_owned))
                    .unwrap_or_default();
                let source = match node {
                    wheel_proto::Node::Pane { kind: wheel_proto::PaneKind::Mirror { source, .. }, .. } => Some(source.clone()),
                    _ => None,
                };
                out.push((id.clone(), kind, name.clone(), title.clone(), source));
            }
            wheel_proto::Node::Split { a, b, .. } => {
                walk(a, out);
                walk(b, out);
            }
        }
    }
    let req = conn.req();
    let ServerMsg::Status { spaces, .. } =
        conn.call(ClientMsg::Status { req: Some(req) }, req).await?
    else {
        return Err(Fail::Other("unexpected reply to status".into()));
    };
    let mut rows = Vec::new();
    for space in &spaces {
        let mut panes = Vec::new();
        for tree in space.trees() {
            walk(tree, &mut panes);
        }
        for (pane, kind, name, title, source) in panes {
            let site = space.site_of(&pane).map_or("", wheel_proto::PaneSite::name);
            let mut row = serde_json::json!({
                "space": space.id, "pane": pane, "kind": kind, "site": site, "name": name, "title": title,
            });
            if let Some(source) = source {
                row["source"] = source.into();
            }
            if let (Some(PaneSite::Popped), Some(frame)) = (space.site_of(&pane), space.frames.get(&pane)) {
                row["frame"] = serde_json::to_value(frame).map_err(other)?;
            }
            rows.push(row);
        }
    }
    if as_json {
        println!("{}", serde_json::to_string_pretty(&rows).map_err(other)?);
        return Ok(());
    }
    for row in &rows {
        let named = row["name"].as_str().or(row["title"].as_str());
        let kind = row["kind"].as_str().unwrap_or_default();
        // A mirror names its source in the kind column, so the columns stay where scripts read
        // them.
        let kind = match row["source"].as_str() {
            Some(source) => format!("{kind}:{source}"),
            None => kind.to_owned(),
        };
        println!(
            "{} {} {} {}{}",
            row["space"].as_str().unwrap_or_default(),
            row["pane"].as_str().unwrap_or_default(),
            kind,
            row["site"].as_str().unwrap_or_default(),
            named.map(|n| format!(" {n}")).unwrap_or_default(),
        );
    }
    if rows.is_empty() {
        eprintln!("[no panes]");
    }
    Ok(())
}

/// What a pane shows, in a few words an agent can act on.
fn pane_shows(kind: &wheel_proto::PaneKind) -> String {
    let v = serde_json::to_value(kind).unwrap_or_default();
    let text = |key: &str| v[key].as_str().map(str::to_owned);
    match v["kind"].as_str().unwrap_or_default() {
        "browser" => text("url").unwrap_or_default(),
        "mirror" => text("source").map(|s| format!("mirror of {s}")).unwrap_or_default(),
        "web" => match (text("scope"), text("name")) {
            (Some(scope), Some(name)) => format!("artifact {name} ({scope})"),
            (None, Some(name)) => format!("artifact {name}"),
            _ => String::new(),
        },
        "terminal" => {
            let mut out = text("cwd").map(|c| format!("cwd {c}")).unwrap_or_default();
            if let Some(agent) = v["agent"]["name"].as_str() {
                out = format!("{out} running {agent}").trim().to_owned();
            }
            out
        }
        "agent" => text("agent").unwrap_or_default(),
        _ => String::new(),
    }
}

/// The panes that touch `pane` along each of its four sides, in the space that holds it.
async fn pane_near(conn: &mut Conn, pane: &str, as_json: bool) -> Result<(), Fail> {
    const EPS: f64 = 1e-9;
    type Rect = (f64, f64, f64, f64);
    fn layout<'a>(
        node: &'a wheel_proto::Node,
        r: Rect,
        out: &mut Vec<(&'a str, &'a wheel_proto::PaneKind, Rect)>,
    ) {
        match node {
            wheel_proto::Node::Pane { id, kind, .. } => out.push((id, kind, r)),
            wheel_proto::Node::Split {
                axis, ratio, a, b, ..
            } => {
                let (x, y, w, h) = r;
                if *axis == wheel_proto::Axis::Horizontal {
                    layout(a, (x, y, w * ratio, h), out);
                    layout(b, (x + w * ratio, y, w * (1.0 - ratio), h), out);
                } else {
                    layout(a, (x, y, w, h * ratio), out);
                    layout(b, (x, y + h * ratio, w, h * (1.0 - ratio)), out);
                }
            }
        }
    }
    let req = conn.req();
    let ServerMsg::Status { spaces, .. } =
        conn.call(ClientMsg::Status { req: Some(req) }, req).await?
    else {
        return Err(Fail::Other("unexpected reply to status".into()));
    };
    let mut rows = Vec::new();
    for space in &spaces {
        let mut panes = Vec::new();
        layout(&space.root, (0.0, 0.0, 1.0, 1.0), &mut panes);
        let Some(&(_, _, (x, y, w, h))) = panes.iter().find(|p| p.0 == pane) else {
            continue;
        };
        let overlap = |a0: f64, a1: f64, b0: f64, b1: f64| a1.min(b1) - a0.max(b0) > EPS;
        for side in ["left", "right", "up", "down"] {
            for &(id, kind, (ox, oy, ow, oh)) in &panes {
                let touches = match side {
                    "left" => (ox + ow - x).abs() < EPS && overlap(y, y + h, oy, oy + oh),
                    "right" => (ox - (x + w)).abs() < EPS && overlap(y, y + h, oy, oy + oh),
                    "up" => (oy + oh - y).abs() < EPS && overlap(x, x + w, ox, ox + ow),
                    _ => (oy - (y + h)).abs() < EPS && overlap(x, x + w, ox, ox + ow),
                };
                if id != pane && touches {
                    let name = serde_json::to_value(kind)
                        .ok()
                        .and_then(|v| v["kind"].as_str().map(str::to_owned))
                        .unwrap_or_default();
                    rows.push(serde_json::json!({
                        "side": side, "pane": id, "kind": name, "shows": pane_shows(kind),
                    }));
                }
            }
        }
        if as_json {
            println!("{}", serde_json::to_string_pretty(&rows).map_err(other)?);
        } else {
            for row in &rows {
                let line = format!(
                    "{} {} {} {}",
                    row["side"].as_str().unwrap_or_default(),
                    row["pane"].as_str().unwrap_or_default(),
                    row["kind"].as_str().unwrap_or_default(),
                    row["shows"].as_str().unwrap_or_default(),
                );
                println!("{}", line.trim_end());
            }
            if rows.is_empty() {
                eprintln!("[no panes beside {pane}]");
            }
        }
        return Ok(());
    }
    Err(Fail::Daemon(format!("no pane {pane}")))
}

/// What `wheel file` does.
#[derive(Subcommand)]
enum FileCommand {
    /// Print the lines of a file around a line (the first lines without one), numbered. Exits 6
    /// when the file does not exist.
    Peek {
        path: String,
        /// Directory a relative path is read against.
        #[arg(long)]
        cwd: Option<String>,
        /// The line to centre on.
        #[arg(long)]
        line: Option<u32>,
        /// Lines each side of it (5 by default, 200 at most).
        #[arg(long)]
        context: Option<u32>,
        #[arg(long)]
        json: bool,
    },
    /// Fetch a picture or video file from the daemon's machine over `GET /file`, the way a phone
    /// does to draw it in a reply. Prints its path, type and size; `--out` writes the
    /// bytes to a file. Exits 6 when the file is not there or not a picture or video.
    Image {
        path: String,
        /// Directory a relative path is read against.
        #[arg(long)]
        cwd: Option<String>,
        /// Write the bytes here.
        #[arg(long)]
        out: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

async fn file(conn: &mut Conn, command: FileCommand) -> Result<(), Fail> {
    let (path, cwd, line, context, json) = match command {
        FileCommand::Peek {
            path,
            cwd,
            line,
            context,
            json,
        } => (path, cwd, line, context, json),
        FileCommand::Image {
            path,
            cwd,
            out,
            json,
        } => return file_image(conn, path, cwd, out, json).await,
    };
    let req = conn.req();
    let msg = ClientMsg::FilePeek {
        req: Some(req),
        path: path.clone(),
        cwd,
        line,
        context,
    };
    let ServerMsg::FilePeek {
        path,
        found,
        start,
        lines,
        error,
        ..
    } = conn.call(msg, req).await?
    else {
        return Err(Fail::Other("unexpected reply to file_peek".into()));
    };
    if json {
        let peek = serde_json::json!({
            "path": path, "found": found, "start": start, "lines": lines, "error": error,
        });
        println!("{}", serde_json::to_string_pretty(&peek).map_err(other)?);
    } else if found {
        println!("{path}");
        for (i, text) in lines.iter().enumerate() {
            println!("{:>5}  {text}", start as usize + i);
        }
    }
    if !found {
        return Err(Fail::Daemon(format!("no file at {path}")));
    }
    if let Some(error) = error {
        return Err(Fail::Other(error));
    }
    Ok(())
}

/// `640x480` as its two numbers, each above zero.
fn parse_size(s: &str) -> Result<(f32, f32), String> {
    let (w, h) = s.split_once('x').ok_or_else(|| format!("{s}: not <width>x<height>"))?;
    match (w.parse::<f32>(), h.parse::<f32>()) {
        (Ok(w), Ok(h)) if w > 0. && h > 0. => Ok((w, h)),
        _ => Err(format!("{s}: not <width>x<height>")),
    }
}

/// `GET /file` on the wheeld `conn` is connected to, with its token.
async fn get_file(conn: &Conn, ask: wheel_proto::fetch::Ask) -> Result<wheel_proto::fetch::Reply, Fail> {
    let (url, trust) = &conn.address;
    let token = url
        .split_once("?token=")
        .map(|(_, token)| token)
        .ok_or_else(|| Fail::Other("this connection has no token to fetch a file with".into()))?;
    let (_, upgrade, io) = within_link_wait(url, transport(url, trust)).await?;
    let authority = upgrade.uri().authority().map(|a| a.to_string()).unwrap_or_default();
    wheel_proto::fetch::get(io, &authority, token, &ask).await.map_err(Fail::Lost)
}

async fn file_image(
    conn: &mut Conn,
    path: String,
    cwd: Option<String>,
    out: Option<String>,
    json: bool,
) -> Result<(), Fail> {
    let ask = wheel_proto::fetch::Ask { path: path.clone(), cwd, ..Default::default() };
    let reply = get_file(conn, ask).await?;
    let found = reply.status == 200;
    let error = (!found).then(|| reply.error());
    let resolved = reply.path.unwrap_or_else(|| path.clone());
    let mime = reply.mime.filter(|_| found);
    let bytes = if found { reply.body } else { Vec::new() };
    if let (true, Some(out)) = (found, &out) {
        std::fs::write(out, &bytes).map_err(other)?;
    }
    if json {
        let image = serde_json::json!({
            "path": resolved, "found": found, "mime": mime, "bytes": bytes.len(), "error": error,
        });
        println!("{}", serde_json::to_string_pretty(&image).map_err(other)?);
    } else if found {
        println!(
            "{resolved} {} {} bytes",
            mime.unwrap_or_default(),
            bytes.len()
        );
    }
    match error {
        Some(error) => Err(Fail::Daemon(error)),
        None => Ok(()),
    }
}

/// The site `--pop` or `--background` asks for; clap refuses both together.
/// `running`, `ended exited 3`, `ended signaled Terminated`, `ended lost` or `gone`.
fn describe_exit(exit: &wheel_proto::PaneExit) -> String {
    use wheel_proto::{PaneExit, TermEndHow};
    match exit {
        PaneExit::Running => "running".into(),
        PaneExit::Gone => "gone".into(),
        PaneExit::Ended(end) => match (end.how, end.code, &end.signal) {
            (TermEndHow::Exited, Some(code), _) => format!("ended exited {code}"),
            (TermEndHow::Signaled, _, Some(signal)) => format!("ended signaled {signal}"),
            (TermEndHow::Lost, ..) => "ended lost".into(),
            _ => "ended".into(),
        },
    }
}

fn site_flag(pop: bool, background: bool) -> Option<wheel_proto::PaneSite> {
    match (pop, background) {
        (true, _) => Some(wheel_proto::PaneSite::Popped),
        (_, true) => Some(wheel_proto::PaneSite::Backgrounded),
        _ => None,
    }
}

/// `pane pop` and `pane background`: a pane already at `site` goes back to the grid, any other
/// goes to `site`. Prints where the pane is after.
async fn pane_toggle(
    conn: &mut Conn,
    pane: String,
    site: wheel_proto::PaneSite,
) -> Result<(), Fail> {
    use wheel_proto::PaneSite;
    let req = conn.req();
    let ServerMsg::Status { spaces, .. } =
        conn.call(ClientMsg::Status { req: Some(req) }, req).await?
    else {
        return Err(Fail::Other("unexpected reply to status".into()));
    };
    let now = spaces
        .iter()
        .find_map(|space| space.site_of(&pane))
        .ok_or_else(|| Fail::Daemon(format!("no pane {pane}")))?;
    let to = if now == site { PaneSite::Grid } else { site };
    simple(conn, |req| ClientMsg::PaneSetSite {
        req: Some(req),
        pane,
        site: to,
    })
    .await?;
    println!("{}", to.name());
    Ok(())
}

/// What `--dir` or `--file` names for a Files pane. The server's machine may be another, so a
/// relative path is made absolute here and left unresolved: the server canonicalizes it.
fn files_path(dir: Option<String>, file: Option<String>, browse: bool) -> Result<Option<wheel_proto::FilesPath>, Fail> {
    let here = |path: String| -> Result<String, Fail> {
        match path.starts_with('~') || std::path::Path::new(&path).is_absolute() {
            true => Ok(path),
            false => Ok(std::path::absolute(&path).map_err(other)?.to_string_lossy().into_owned()),
        }
    };
    Ok(match (dir, file) {
        (Some(dir), _) if browse => Some(wheel_proto::FilesPath::Browse(here(dir)?)),
        (Some(dir), _) => Some(wheel_proto::FilesPath::Dir(here(dir)?)),
        (_, Some(file)) => Some(wheel_proto::FilesPath::File(here(file)?)),
        _ => None,
    })
}

async fn pane(conn: &mut Conn, command: PaneCommand) -> Result<(), Fail> {
    match command {
        PaneCommand::Open {
            pane,
            dir,
            page,
            home,
            artifact,
            scope,
            files_dir,
            file,
            browse,
            focus,
            pop,
            background,
        } => {
            let site = site_flag(pop, background);
            let files = files_path(files_dir, file, browse)?;
            create(conn, |req| ClientMsg::PaneOpen {
                reuse: false,
                req: Some(req),
                pane,
                files,
                dir,
                url: page,
                home,
                artifact,
                scope,
                focus,
                site,
            })
            .await
        }
        PaneCommand::Run {
            pane,
            command,
            focus,
            pop,
            background,
            exec,
        } => {
            let site = site_flag(pop, background);
            create(conn, |req| ClientMsg::PaneRun {
                req: Some(req),
                pane,
                command,
                focus,
                site,
                exec,
            })
            .await
        }
        PaneCommand::Exit { pane, wait, timeout, json } => {
            let req = conn.req();
            let wait_ms = wait.then(|| timeout.saturating_mul(1000));
            let within = Duration::from_secs(10 + if wait { timeout } else { 0 });
            let ServerMsg::PaneExit { exit, .. } = conn
                .call_within(ClientMsg::PaneExit { req: Some(req), pane: pane.clone(), wait_ms }, req, within)
                .await?
            else {
                return Err(Fail::Other("unexpected reply to pane_exit".into()));
            };
            if json {
                let mut value = serde_json::to_value(&exit).map_err(other)?;
                value["pane"] = pane.into();
                println!("{value}");
            } else {
                println!("{}", describe_exit(&exit));
            }
            Ok(())
        }
        PaneCommand::Pop { pane } => pane_toggle(conn, pane, wheel_proto::PaneSite::Popped).await,
        PaneCommand::Background { pane } => {
            pane_toggle(conn, pane, wheel_proto::PaneSite::Backgrounded).await
        }
        PaneCommand::Near { pane, json } => pane_near(conn, &pane, json).await,
        PaneCommand::Ls { json } => pane_ls(conn, json).await,
        PaneCommand::Split {
            pane,
            dir,
            focus,
            pop,
            background,
        } => {
            let site = site_flag(pop, background);
            let req = conn.req();
            let msg = ClientMsg::PaneSplit {
                req: Some(req),
                pane,
                dir,
                focus,
                site,
            };
            match conn.call(msg, req).await? {
                ServerMsg::Created {
                    id,
                    placed_by: Some(strategy),
                    ..
                } => println!("{id} placed by {strategy}"),
                ServerMsg::Created { id, .. } => println!("{id}"),
                other => return Err(Fail::Other(format!("unexpected reply {other:?}"))),
            }
            Ok(())
        }
        PaneCommand::Place { pane, frame } => {
            simple(conn, |req| ClientMsg::PaneSetFrame { req: Some(req), pane, frame }).await
        }
        PaneCommand::Swap { pane, with } => {
            simple(conn, |req| ClientMsg::PaneSwap {
                req: Some(req),
                pane,
                with,
            })
            .await
        }
        PaneCommand::Move {
            pane,
            target,
            dir,
            end_of,
            new_space,
            name,
            focus,
        } => {
            let to = match (target, dir, end_of, new_space) {
                (Some(pane), Some(dir), None, false) => {
                    wheel_proto::MoveTarget::Beside { pane, dir }
                }
                (None, None, Some(space), false) => wheel_proto::MoveTarget::End {
                    space: resolve_space(conn, &space).await?,
                },
                (None, None, None, true) => wheel_proto::MoveTarget::NewSpace { name, focus },
                _ => {
                    return Err(Fail::Other(
                        "pane move needs <target> <side>, --end-of <space> or --new-space".into(),
                    ))
                }
            };
            simple(conn, |req| ClientMsg::PaneMove {
                req: Some(req),
                pane,
                to,
            })
            .await
        }
        PaneCommand::Mirror { source, space } => {
            let space = resolve_space(conn, &space).await?;
            let req = conn.req();
            match conn.call(ClientMsg::PaneMirror { req: Some(req), source, space }, req).await? {
                ServerMsg::Created { id, .. } => println!("{id}"),
                other => return Err(Fail::Other(format!("unexpected reply {other:?}"))),
            }
            Ok(())
        }
        PaneCommand::Close { pane, force } => {
            simple(conn, |req| ClientMsg::PaneClose {
                req: Some(req),
                pane,
                force,
            })
            .await
        }
        PaneCommand::Info { pane, json } => {
            let req = conn.req();
            let msg = ClientMsg::PaneInfo {
                req: Some(req),
                pane,
            };
            match conn.call(msg, req).await? {
                ServerMsg::PaneInfo {
                    pane,
                    kind,
                    fields,
                    login,
                    reference,
                    ..
                } => {
                    if json {
                        let value = serde_json::json!({"pane": pane, "kind": kind, "fields": fields, "login": login, "reference": reference});
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&value).unwrap_or_default()
                        );
                    } else {
                        println!("{kind} {pane}");
                        for f in &fields {
                            println!("{}: {}", f.label, f.value);
                        }
                        println!("\n{reference}");
                    }
                    Ok(())
                }
                other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
            }
        }
        PaneCommand::Data { pane, feed } => {
            let req = conn.req();
            // wheeld gives a plugin's backend 30 s to send its values.
            let msg = ClientMsg::PaneData { req: Some(req), pane };
            let ServerMsg::PaneData { mut data, .. } = conn.call_within(msg, req, Duration::from_secs(60)).await? else {
                return Err(Fail::Other("unexpected reply to pane_data".into()));
            };
            if let Some(name) = feed {
                let read: Vec<String> = data.feeds.iter().map(|f| f.feed.clone()).collect();
                data.feeds.retain(|f| f.feed == name);
                if data.feeds.is_empty() {
                    return Err(Fail::Other(format!("the pane reads no feed {name}; it reads: {}", read.join(", "))));
                }
            }
            println!("{}", serde_json::to_string_pretty(&data).map_err(other)?);
            Ok(())
        }
        PaneCommand::View { pane, to } => {
            let req = conn.req();
            let msg = ClientMsg::PaneView {
                req: Some(req),
                pane,
                to,
            };
            match conn.call_within(msg, req, Duration::from_secs(70)).await? {
                ServerMsg::PaneView {
                    view,
                    conversation,
                    switch_ms,
                    ..
                } => {
                    let view = view
                        .map(|v| serde_json::to_value(v).unwrap_or_default())
                        .and_then(|v| v.as_str().map(str::to_owned));
                    print!(
                        "{} {}",
                        view.as_deref().unwrap_or("-"),
                        conversation.as_deref().unwrap_or("-")
                    );
                    if let Some(ms) = switch_ms {
                        print!(" switched in {ms}ms");
                    }
                    println!();
                    Ok(())
                }
                other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
            }
        }
        PaneCommand::Start {
            pane,
            kind,
            message,
            agent,
            model,
            permission_mode,
            sandbox,
            dir,
        } => {
            let req = conn.req();
            let wanted = dir.clone();
            let msg = ClientMsg::PaneStart {
                req: Some(req),
                pane,
                kind,
                message,
                agent,
                model,
                permission_mode,
                sandbox,
                dir,
            };
            let ServerMsg::Started {
                pane,
                agent,
                state,
                ..
            } = conn.call_within(msg, req, Duration::from_secs(70)).await?
            else {
                return Err(Fail::Other("unexpected reply to pane start".into()));
            };
            // A wheeld from before `dir` ignores it and starts the agent in the space's
            // directory, so the pane is asked where the agent runs.
            if let Some(wanted) = wanted {
                let req = conn.req();
                let info = ClientMsg::PaneInfo { req: Some(req), pane: pane.clone() };
                let ServerMsg::PaneInfo { fields, .. } = conn.call(info, req).await? else {
                    return Err(Fail::Other("unexpected reply to pane info".into()));
                };
                let ran = fields.iter().find(|f| f.label == "Directory").map(|f| f.value.as_str());
                if ran != Some(wanted.as_str()) {
                    return Err(Fail::Other(format!(
                        "agent {} runs in {}, not {wanted}: this wheeld predates --dir; restart it",
                        agent.as_deref().unwrap_or("-"),
                        ran.unwrap_or("an unknown directory"),
                    )));
                }
            }
            let started = serde_json::json!({ "pane": pane, "agent": agent, "state": state });
            println!("{}", serde_json::to_string_pretty(&started).map_err(other)?);
            Ok(())
        }
        PaneCommand::Kind {
            pane,
            kind,
            artifact,
            scope,
            page,
            home,
            plugin,
            plugin_pane,
            dir,
            file,
            browse,
        } => {
            let files = files_path(dir, file, browse)?;
            simple(conn, |req| ClientMsg::PaneSetKind {
                files,
                req: Some(req),
                pane,
                kind,
                artifact,
                scope,
                url: page,
                home,
                plugin: plugin
                    .zip(plugin_pane)
                    .map(|(plugin, pane)| wheel_proto::PluginPaneRef { plugin, pane }),
            })
            .await
        }
        PaneCommand::Reload { pane, env, unset_env } => {
            let mut set = std::collections::BTreeMap::new();
            for (name, value) in env {
                if set.insert(name.clone(), value).is_some() {
                    return Err(Fail::Other(format!("--env names {name} twice; name it once")));
                }
            }
            let req = conn.req();
            let msg = ClientMsg::PaneReload {
                req: Some(req),
                pane,
                set,
                unset: unset_env,
            };
            // An agent's reload asks the login shell (up to 20s) and waits for the agent (up to 60s).
            match conn.call_within(msg, req, Duration::from_secs(90)).await? {
                // The agent was busy: the reload waits in its queue.
                ServerMsg::AgentQueued { agent, turn, .. } => {
                    println!("{agent} turn {turn}");
                    Ok(())
                }
                _ => Ok(()),
            }
        }
        PaneCommand::Home { pane, page } => {
            let req = conn.req();
            let msg = ClientMsg::PaneHome {
                req: Some(req),
                pane,
                url: page,
            };
            match conn.call(msg, req).await? {
                ServerMsg::PaneHome { url, .. } => {
                    println!("{url}");
                    Ok(())
                }
                other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
            }
        }
        PaneCommand::Page { pane, page, on } => {
            let req = conn.req();
            let msg = ClientMsg::PaneBrowserOpen {
                req: Some(req),
                pane,
                text: page,
                on: Some(on),
            };
            match conn.call_within(msg, req, Duration::from_secs(60)).await? {
                ServerMsg::Opened { url, .. } => {
                    println!("{url}");
                    Ok(())
                }
                other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
            }
        }
        PaneCommand::Report {
            status,
            reason,
            hook_input,
            pane,
        } => {
            let Some(pane) = pane else {
                unreachable!("main exits before connecting when there is no pane")
            };
            // A person typing the command has no hook input to give, so a terminal is not read.
            let reason = if hook_input && !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
                use std::io::Read as _;
                let mut raw = Vec::new();
                let _ = std::io::stdin().read_to_end(&mut raw);
                hook::reason(&serde_json::from_slice(&raw).unwrap_or_default())
            } else {
                reason
            };
            simple(conn, |req| ClientMsg::PaneReport {
                req: Some(req),
                pane,
                status,
                reason,
            })
            .await
        }
        PaneCommand::ReportContext { used, size, pane } => {
            let Some(pane) = pane else {
                unreachable!("main exits before connecting when there is no pane")
            };
            simple(conn, |req| ClientMsg::PaneReportContext {
                req: Some(req),
                pane,
                context: wheel_proto::ContextUse { used, size },
            })
            .await
        }
        PaneCommand::ReportConversation { conversation, pane } => {
            let Some(pane) = pane else {
                unreachable!("main exits before connecting when there is no pane")
            };
            let conversation = match conversation {
                Some(conversation) => conversation,
                None => {
                    use std::io::Read as _;
                    let mut raw = Vec::new();
                    let _ = std::io::stdin().read_to_end(&mut raw);
                    let input: serde_json::Value = serde_json::from_slice(&raw).unwrap_or_default();
                    match input["session_id"].as_str() {
                        Some(id) if !id.is_empty() => id.to_string(),
                        _ => return Err(Fail::Other("no session_id in the hook input".into())),
                    }
                }
            };
            simple(conn, |req| ClientMsg::PaneReportConversation {
                req: Some(req),
                pane,
                conversation,
                pid: std::process::id(),
            })
            .await
        }
        PaneCommand::Statusline { .. } | PaneCommand::Feed { .. } => unreachable!("handled before connecting"),
        PaneCommand::WaitReload { pane, timeout } => wait_reload(conn, pane, timeout).await,
        PaneCommand::Console {
            pane,
            follow,
            since,
            json,
            on,
        } => {
            let req = conn.req();
            let side = on.clone().unwrap_or_else(|| "mac".into());
            let msg = ClientMsg::PaneConsoleRead {
                req: Some(req),
                pane: pane.clone(),
                since,
                on,
            };
            let ServerMsg::Console { entries, .. } = conn.call(msg, req).await? else {
                return Err(Fail::Other("unexpected reply to pane console".into()));
            };
            for entry in &entries {
                print_console(entry, json);
            }
            // A message appended just before the read was served is also held as a broadcast.
            let printed = entries;
            if !follow {
                return Ok(());
            }
            loop {
                match conn.recv(Duration::from_secs(3600)).await? {
                    Some(ServerMsg::PaneConsoleAppended {
                        pane: changed,
                        on: written_on,
                        entries,
                    }) if changed == pane && written_on == side => {
                        for entry in entries
                            .iter()
                            .filter(|e| since.is_none_or(|t| e.time > t) && !printed.contains(e))
                        {
                            print_console(entry, json);
                        }
                    }
                    _ => {}
                }
            }
        }
        PaneCommand::Eval { pane, script, on, frame } => {
            let req = conn.req();
            let (action, arg) = match frame {
                Some(frame) => ("eval_frame", serde_json::json!({"frame": frame, "script": script}).to_string()),
                None => ("eval", script),
            };
            let msg = ClientMsg::PaneInspect {
                req: Some(req),
                pane,
                action: action.into(),
                arg: Some(arg),
                path: None,
                on,
            };
            match conn.call_within(msg, req, Duration::from_secs(60)).await? {
                ServerMsg::Inspected { text, .. } => {
                    println!("{text}");
                    Ok(())
                }
                other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
            }
        }
        PaneCommand::Observe { pane, shot } => {
            let text = inspect_text(conn, &pane, "observe", None, None).await?;
            let mut seen: serde_json::Value = serde_json::from_str(&text).map_err(other)?;
            if let Some(out) = shot {
                let path = std::path::absolute(&out).map_err(other)?.to_string_lossy().into_owned();
                let req = conn.req();
                let msg = ClientMsg::PaneShot { req: Some(req), pane, path, on: None, full: false };
                let ServerMsg::PaneShot { path, .. } = conn.call_within(msg, req, Duration::from_secs(60)).await? else {
                    return Err(Fail::Other("unexpected reply to pane shot".into()));
                };
                seen["shot"] = path.into();
            }
            println!("{seen}");
            Ok(())
        }
        PaneCommand::Click { pane, element } => {
            drive_pane(conn, &pane, "click", serde_json::json!({"id": element}), None).await
        }
        PaneCommand::Type { pane, element, text } => {
            drive_pane(conn, &pane, "type", serde_json::json!({"id": element, "text": text}), None).await
        }
        PaneCommand::Set { pane, element, text } => {
            drive_pane(conn, &pane, "set", serde_json::json!({"id": element, "text": text}), None).await
        }
        PaneCommand::Key { pane, key, element } => {
            drive_pane(conn, &pane, "key", serde_json::json!({"id": element, "key": key}), None).await
        }
        PaneCommand::Scroll { pane, by, element } => {
            let (dx, dy) = by
                .split_once(',')
                .and_then(|(x, y)| Some((x.trim().parse::<f64>().ok()?, y.trim().parse::<f64>().ok()?)))
                .ok_or_else(|| Fail::Other(format!("scroll takes dx,dy, not {by}")))?;
            drive_pane(conn, &pane, "scroll", serde_json::json!({"id": element, "dx": dx, "dy": dy}), None).await
        }
        PaneCommand::Dom { pane, selector, on } => {
            let req = conn.req();
            let msg = ClientMsg::PaneInspect {
                req: Some(req),
                pane,
                action: "dom".into(),
                arg: selector,
                path: None,
                on,
            };
            match conn.call_within(msg, req, Duration::from_secs(60)).await? {
                ServerMsg::Inspected { text, .. } => {
                    println!("{text}");
                    Ok(())
                }
                other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
            }
        }
        PaneCommand::Where { pane, on } => {
            let req = conn.req();
            let msg = ClientMsg::PaneInspect {
                req: Some(req),
                pane,
                action: "where".into(),
                arg: None,
                path: None,
                on,
            };
            match conn.call_within(msg, req, Duration::from_secs(10)).await? {
                ServerMsg::Inspected { text, .. } => {
                    println!("{text}");
                    Ok(())
                }
                other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
            }
        }
        PaneCommand::Shot {
            pane,
            out,
            selector,
            on,
            full,
            composite,
        } => {
            let path = std::path::absolute(&out).map_err(other)?;
            let req = conn.req();
            let path = path.to_string_lossy().into_owned();
            let msg = match selector {
                None if composite => ClientMsg::PaneInspect {
                    req: Some(req),
                    pane,
                    action: "composite".into(),
                    arg: None,
                    path: Some(path),
                    on,
                },
                Some(selector) => ClientMsg::PaneInspect {
                    req: Some(req),
                    pane,
                    action: "shot".into(),
                    arg: Some(selector),
                    path: Some(path),
                    on,
                },
                None => ClientMsg::PaneShot {
                    req: Some(req),
                    pane,
                    path,
                    on,
                    full,
                },
            };
            match conn.call_within(msg, req, Duration::from_secs(60)).await? {
                ServerMsg::PaneShot { path, .. } => {
                    println!("{path}");
                    Ok(())
                }
                other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
            }
        }
        PaneCommand::Render { pane, out, size, scale, profile, wait } => {
            let out = std::path::absolute(&out).map_err(other)?;
            let req = conn.req();
            let msg = ClientMsg::PaneRender {
                req: Some(req),
                pane,
                width: size.map(|(w, _)| w),
                height: size.map(|(_, h)| h),
                scale,
                profile,
                wait,
            };
            // wheeld gives a web page 60 s beyond the wait asked for, and runs two at once.
            let allowed = Duration::from_secs(150) + Duration::from_secs_f32(wait.filter(|w| (0. ..=60.).contains(w)).unwrap_or(0.));
            let ServerMsg::PaneRendered { path, width, height, renderer, ms, notes, .. } = conn.call_within(msg, req, allowed).await? else {
                return Err(Fail::Other("unexpected reply to pane_render".into()));
            };
            // The bytes come over HTTP, so a render on another machine's wheeld lands here too.
            let reply = get_file(conn, wheel_proto::fetch::Ask { path: path.clone(), ..Default::default() }).await?;
            if reply.status != 200 {
                return Err(Fail::Other(format!("reading the render {path}: {}", reply.error())));
            }
            std::fs::write(&out, &reply.body).map_err(other)?;
            println!("{} {width}x{height} {renderer} {ms}ms", out.display());
            for note in notes {
                eprintln!("note: {note}");
            }
            Ok(())
        }
        PaneCommand::Record {
            pane,
            out,
            seconds,
            on,
            composite,
        } => {
            let path = std::path::absolute(&out).map_err(other)?;
            let req = conn.req();
            let msg = ClientMsg::PaneInspect {
                req: Some(req),
                pane,
                action: if composite { "record-composite" } else { "record" }.into(),
                arg: Some(seconds.to_string()),
                path: Some(path.to_string_lossy().into_owned()),
                on,
            };
            let wait = Duration::from_secs(seconds.min(3600) + 60);
            match conn.call_within(msg, req, wait).await? {
                ServerMsg::PaneRecorded {
                    path,
                    frames,
                    millis,
                    ..
                } => {
                    println!("{path} {frames} frames {:.2} s", millis as f64 / 1000.0);
                    Ok(())
                }
                other => Err(Fail::Other(format!("unexpected reply {other:?}"))),
            }
        }
        PaneCommand::Focus { pane } => {
            simple(conn, |req| ClientMsg::Focus {
                req: Some(req),
                space: None,
                pane: Some(pane),
            })
            .await
        }
        PaneCommand::Ratio { split, ratio } => {
            simple(conn, |req| ClientMsg::SplitRatio {
                req: Some(req),
                split,
                ratio,
            })
            .await
        }
        PaneCommand::Rename { pane, name } => {
            simple(conn, |req| ClientMsg::PaneRename {
                req: Some(req),
                pane,
                name: name.unwrap_or_default(),
            })
            .await
        }
        PaneCommand::Pin { pane, state } => {
            simple(conn, |req| ClientMsg::PanePin {
                req: Some(req),
                pane,
                on: state == "on",
            })
            .await
        }
        PaneCommand::Push { pane, state } => {
            simple(conn, |req| ClientMsg::PanePush {
                req: Some(req),
                pane,
                on: state == "on",
            })
            .await
        }
    }
}

/// Claude Code's status line inside a Wheel pane. Whatever goes wrong reporting, the person's own
/// status line still prints: it is their screen, and the report is Wheel's business.
async fn statusline(url: &str, token_file: Option<PathBuf>, pane: Option<String>) -> ExitCode {
    use std::io::Read as _;
    let mut raw = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut raw);
    let input: serde_json::Value = serde_json::from_slice(&raw).unwrap_or_default();
    if let (Some(pane), Some(context)) = (
        pane.filter(|p| !p.is_empty()),
        statusline::context_of(&input),
    ) {
        let report = async {
            let mut conn = Conn::open(url, token_file).await?;
            simple(&mut conn, |req| ClientMsg::PaneReportContext {
                req: Some(req),
                pane,
                context,
            })
            .await
        };
        match tokio::time::timeout(Duration::from_secs(2), report).await {
            Ok(Ok(())) => {}
            Ok(Err(fail)) => eprintln!("wheel: context report failed: {fail}"),
            Err(_) => eprintln!("wheel: context report timed out"),
        }
    }
    let cwd = statusline::cwd_of(&input).or_else(|| std::env::current_dir().ok());
    let command = statusline::config_dir()
        .and_then(|config| statusline::person_command(cwd.as_deref(), &config));
    let Some(command) = command else {
        return ExitCode::SUCCESS;
    };
    let child = std::process::Command::new("sh")
        .arg("-c")
        .arg(&command)
        .stdin(std::process::Stdio::piped())
        .spawn();
    let Ok(mut child) = child else {
        return ExitCode::SUCCESS;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&raw);
    }
    let _ = child.wait();
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    // Rust ignores SIGPIPE, so `wheel ... | head` makes `println!` panic; the default action ends
    // the process quietly, as every other command-line tool does.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    // A command for another server must never take this machine's pane, space or wheeld as its
    // default: ids belong to the server that made them. Cleared before clap reads the environment
    // and before any other thread starts.
    let args: Vec<String> = std::env::args().collect();
    if servers::selector_in(&args).is_some_and(|s| !servers::is_local(&s)) {
        for var in ["WHEEL_PANE", "WHEEL_SPACE", "WHEEL_URL", "WHEEL_TOKEN_FILE"] {
            std::env::remove_var(var);
        }
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("start the async runtime")
        .block_on(run())
}

async fn run() -> ExitCode {
    let cli = Cli::parse();
    if cli.skill {
        print!("{SKILL}");
        return ExitCode::SUCCESS;
    }
    let Some(command) = cli.command else {
        let _ = <Cli as clap::CommandFactory>::command().print_help();
        return ExitCode::from(2);
    };
    if let Command::Server(command) = command {
        return match server_command(command, &cli.url, cli.token_file).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(fail) => {
                eprintln!("wheel: {fail}");
                ExitCode::from(fail.code())
            }
        };
    }
    if let Command::Install { status, dir } = command {
        return match install(status, dir) {
            Ok(()) => ExitCode::SUCCESS,
            Err(fail) => {
                eprintln!("wheel: {fail}");
                ExitCode::from(fail.code())
            }
        };
    }
    if let Command::Pane(
        PaneCommand::Report { pane, .. }
        | PaneCommand::ReportContext { pane, .. }
        | PaneCommand::ReportConversation { pane, .. },
    ) = &command
    {
        if pane.as_deref().is_none_or(str::is_empty) {
            return ExitCode::SUCCESS;
        }
    }
    if let Command::Remote(RemoteCommand::Local) = command {
        return match ssh::remote_local(&cli.url, cli.token_file).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(fail) => {
                eprintln!("wheel: {fail}");
                ExitCode::from(fail.code())
            }
        };
    }
    if let Command::Pane(PaneCommand::Statusline { pane }) = command {
        return statusline(&cli.url, cli.token_file, pane).await;
    }
    if let Command::Pane(PaneCommand::Feed { pane, app: _, on }) = &command {
        let phone = on.as_deref() == Some("phone");
        return match feed_address(&cli.url, cli.server.as_deref(), cli.token_file, pane.as_deref(), phone).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(fail) => {
                eprintln!("wheel: {fail}");
                ExitCode::from(fail.code())
            }
        };
    }
    let remote = cli.server.as_deref().filter(|s| !servers::is_local(s));
    let result = async {
        if let Some(server) = remote {
            refuse_relative(&command, server)?;
        }
        let remote = remote.is_some();
        let mut conn = match cli.server.as_deref() {
            None => Conn::open(&cli.url, cli.token_file).await?,
            Some(selector) if servers::is_local(selector) => Conn::open(&cli.url, cli.token_file).await?,
            Some(selector) => {
                let (path, list) = server_list()?;
                let server = server_named(&list, selector)?;
                if !server.enabled {
                    return Err(Fail::Other(format!(
                        "server {} is disabled; `wheel server enable {}` lets commands reach it",
                        server.label, server.label
                    )));
                }
                open_server(&path, server).await?.0
            }
        };
        if checks_level(&command) {
            conn.require_compatible_server().await?;
        }
        match command {
            Command::Install { .. } | Command::Server(_) | Command::Remote(RemoteCommand::Local) => {
                unreachable!("handled before connecting")
            }
            Command::Status { .. } => status(&mut conn).await,
            Command::Restart { staged } => conn.restart(staged).await,
            Command::Usage => usage(&mut conn).await,
            Command::Strip(StripCommand::Usage { text }) => strip_usage(&mut conn, text).await,
            Command::Notify {
                text,
                level,
                id,
                pane,
                buttons,
                clear,
            } => {
                let dir = (!remote).then(|| std::env::current_dir().ok()).flatten().map(|d| d.display().to_string());
                notify(&mut conn, text, level, id, pane, buttons, dir, clear).await
            }
            Command::Work(WorkCommand::Set {
                items,
                stage,
                note,
                pane,
            }) => {
                if items.is_empty() && stage.is_none() && note.is_none() {
                    return Err(Fail::Other(
                        "nothing to declare: pass --item, --stage or --note, or use `wheel work clear`"
                            .into(),
                    ));
                }
                let pane = work_pane(pane)?;
                simple(&mut conn, |req| ClientMsg::WorkSet {
                    req: Some(req),
                    pane,
                    items,
                    stage,
                    note,
                })
                .await
            }
            Command::Work(WorkCommand::Clear { pane }) => {
                let pane = work_pane(pane)?;
                simple(&mut conn, |req| ClientMsg::WorkSet {
                    req: Some(req),
                    pane,
                    items: Vec::new(),
                    stage: None,
                    note: None,
                })
                .await
            }
            Command::Window(command) => window(&mut conn, command).await,
            Command::Remote(RemoteCommand::Info) => remote_info(&mut conn).await,
            Command::Remote(RemoteCommand::Pair { address, qr }) => remote_pair(&mut conn, address, qr).await,
            Command::Remote(RemoteCommand::Devices { json }) => remote_devices(&mut conn, json).await,
            Command::Remote(RemoteCommand::Revoke { id }) => remote_revoke(&mut conn, id).await,
            Command::Remote(RemoteCommand::Allow { id }) => {
                simple(&mut conn, |req| ClientMsg::DeviceAllow { req: Some(req), id }).await
            }
            Command::Push(PushCommand::Test { event }) => push_test(&mut conn, event).await,
            Command::Push(PushCommand::Send { title, body, pane }) => {
                simple(&mut conn, |req| ClientMsg::PushSend { req: Some(req), title, body, pane }).await
            }
            Command::Term(TermCommand::Open { cwd, cols, rows }) => {
                term_open(&mut conn, cwd, cols, rows).await
            }
            Command::Term(TermCommand::Send {
                id,
                text,
                paste,
                enter,
                keys,
            }) => term_send(&mut conn, id, text, paste, enter, keys).await,
            Command::Term(TermCommand::Read {
                id,
                until,
                new,
                timeout,
            }) => term_read(&mut conn, id, until, new, timeout).await,
            Command::Term(TermCommand::Close { id }) => {
                simple(&mut conn, |req| ClientMsg::TermClose { req: Some(req), id }).await
            }
            Command::Agent(AgentCommand::Config {
                agent,
                config,
                value,
                json,
            }) => agent_config(&mut conn, agent, config, value, json).await,
            Command::Agent(AgentCommand::Context { agent, json }) => {
                agent_context(&mut conn, agent, json).await
            }
            Command::Agent(AgentCommand::Conversations { agent, json, limit, before, before_id }) => {
                agent_conversations(&mut conn, agent, json, limit, before, before_id).await
            }
            Command::Agent(AgentCommand::History { agent, id }) => {
                agent_history(&mut conn, agent, id).await
            }
            Command::Agent(AgentCommand::New { agent }) => {
                agent_switch(&mut conn, |req| ClientMsg::AgentConversationNew { req: Some(req), agent }).await
            }
            Command::Agent(AgentCommand::Resume { agent, id }) => {
                agent_switch(&mut conn, |req| ClientMsg::AgentConversationResume { req: Some(req), agent, id }).await
            }
            Command::Agent(AgentCommand::Rewind { agent, turns }) => {
                agent_switch(&mut conn, |req| ClientMsg::AgentRewind { req: Some(req), agent, turns }).await
            }
            Command::Agent(AgentCommand::Fork { agent, turns }) => {
                let req = conn.req();
                let msg = ClientMsg::AgentFork { req: Some(req), agent, turns };
                // A real agent takes up to a minute to come up.
                let reply = conn.call_within(msg, req, Duration::from_secs(120)).await?;
                let ServerMsg::Started { pane, agent, .. } = reply else {
                    return Err(Fail::Other(format!("unexpected reply {reply:?}")));
                };
                println!("{pane} {}", agent.unwrap_or_default());
                Ok(())
            }
            Command::Agent(AgentCommand::Send {
                agent,
                text,
                timeout,
                hold,
            }) => agent_send(&mut conn, agent, text, timeout, hold).await,
            Command::Agent(AgentCommand::Read { agent, json }) => {
                agent_read(&mut conn, agent, json).await
            }
            Command::Agent(AgentCommand::Commands { agent, json }) => {
                agent_commands(&mut conn, agent, json).await
            }
            Command::Agent(AgentCommand::Cancel { agent }) => {
                agent_cancel(&mut conn, agent).await
            }
            Command::Agent(AgentCommand::Unsend { agent, turn }) => {
                agent_unsend(&mut conn, agent, turn).await
            }
            Command::Agent(AgentCommand::Card { pane, artifact, agent }) => {
                let Some(agent) = agent else {
                    return Err(Fail::Other("no agent: give --agent, or run this in a Wheel pane".into()));
                };
                simple(&mut conn, |req| ClientMsg::AgentCard { req: Some(req), agent, pane, artifact }).await
            }
            Command::Agent(AgentCommand::Steps { steps, at, next, done, clear, agent, json }) => {
                let Some(agent) = agent else {
                    return Err(Fail::Other("no agent: give --agent, or run this in a Wheel pane".into()));
                };
                let change = if next {
                    Some(StepsChange::Next)
                } else if done {
                    Some(StepsChange::Done)
                } else if clear {
                    Some(StepsChange::Clear)
                } else {
                    (!steps.is_empty()).then(|| StepsChange::Set { steps, at: at.unwrap_or(1) })
                };
                agent_steps(&mut conn, agent, change, json).await
            }
            Command::Agent(AgentCommand::SendNow { agent, turn }) => {
                agent_send_now(&mut conn, agent, turn).await
            }
            Command::Agent(AgentCommand::ClearQueue { agent }) => {
                agent_clear_queue(&mut conn, agent).await
            }
            Command::Agent(AgentCommand::Wait { agent, timeout }) => {
                agent_wait(&mut conn, agent, timeout).await
            }
            Command::Agent(AgentCommand::Watch) => agent_watch(&mut conn).await,
            Command::Agent(AgentCommand::Events { follow }) => agent_events(&mut conn, follow).await,
            Command::Agent(AgentCommand::Voice { agent }) => agent_voice(&mut conn, agent).await,
            Command::Perm(PermCommand::List) => perm_list(&mut conn).await,
            Command::Perm(PermCommand::Answer { id, choice }) => {
                let id = perm_id(&mut conn, id).await?;
                simple(&mut conn, |req| ClientMsg::PermAnswer {
                    req: Some(req),
                    id,
                    choice,
                })
                .await
            }
            Command::Perm(PermCommand::Wait { timeout }) => perm_wait(&mut conn, timeout).await,
            Command::Space(command) => space(&mut conn, command, remote).await,
            Command::Session(command) => session(&mut conn, command).await,
            Command::Client(command) => client(&mut conn, command).await,
            Command::Pane(command) => pane(&mut conn, command).await,
            Command::File(command) => file(&mut conn, command).await,
            Command::Artifact(ArtifactCommand::New {
                name,
                scope,
                space,
                path,
                ends_with_agent,
                expires,
                renderer,
                files,
                reply_to,
                notify,
                description,
                url,
            }) => {
                let space = default_space(&mut conn, space).await?;
                let ends_with_pane = if ends_with_agent {
                    Some(std::env::var("WHEEL_PANE").map_err(|_| {
                        Fail::Usage(
                            "--ends-with-agent needs the agent pane this runs in, and WHEEL_PANE is not set; run it from an agent pane".into(),
                        )
                    })?)
                } else {
                    None
                };
                artifact_new(&mut conn, name, scope, space, path, ends_with_pane, expires, renderer, files, reply_to, notify, description, url, remote).await
            }
            Command::Artifact(ArtifactCommand::Add {
                path,
                name,
                scope,
                space,
                title,
                description,
                command,
                every,
                json,
            }) => {
                let space = default_space(&mut conn, space).await?;
                artifact_add(
                    &mut conn, path, name, scope, space, title, description, command, every, json,
                )
                .await
            }
            Command::Artifact(ArtifactCommand::Remove { name, scope, space }) => {
                let space = default_space(&mut conn, space).await?;
                artifact_remove(&mut conn, name, scope, space).await
            }
            Command::Artifact(ArtifactCommand::Promote {
                name,
                scope,
                to,
                space,
                from,
            }) => {
                let space = default_space(&mut conn, space).await?;
                artifact_promote(&mut conn, name, to, scope, space, from).await
            }
            Command::Artifact(ArtifactCommand::Ls { space, json }) => {
                let space = default_space(&mut conn, space).await?;
                artifact_ls(&mut conn, space, json).await
            }
            Command::Link(LinkCommand::Preview { address, space, json }) => {
                link_preview(&mut conn, address, space, json).await
            }
            Command::Plugin(PluginCommand::Ls { space, json }) => {
                let space = default_space(&mut conn, space).await?;
                plugin_ls(&mut conn, space, json).await
            }
            Command::Plugin(PluginCommand::Describe { plugin, space, json }) => {
                let space = default_space(&mut conn, space).await?;
                plugin_help(&mut conn, plugin, space, json).await
            }
            Command::Plugin(PluginCommand::Logs { plugin, space, tail }) => {
                let space = default_space(&mut conn, space).await?;
                plugin_logs(&mut conn, plugin, space, tail).await
            }
            Command::Plugin(PluginCommand::Restart { plugin, space }) => {
                let space = default_space(&mut conn, space).await?;
                plugin_restart(&mut conn, plugin, space).await
            }
            Command::Plugin(PluginCommand::Feed {
                pane,
                feed,
                params,
                count,
            }) => plugin_feed(&mut conn, pane, feed, params, count).await,
            Command::Plugin(PluginCommand::Action { pane, action, args, args_file }) => {
                let args = match args_file.as_deref() {
                    None => args,
                    Some("-") => {
                        let mut text = String::new();
                        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
                            .map_err(|e| Fail::Other(format!("cannot read the arguments from standard input: {e}")))?;
                        text
                    }
                    Some(path) => std::fs::read_to_string(path)
                        .map_err(|e| Fail::Other(format!("cannot read {path}: {e}")))?,
                };
                plugin_action(&mut conn, pane, action, args).await
            }
            Command::Plugin(PluginCommand::Stream { pane, stream }) => plugin_stream(&mut conn, pane, stream).await,
            Command::Stream(command) => stream(&mut conn, command).await,
            Command::Store(command) => store(&mut conn, command).await,
            Command::Bookmark(BookmarkCommand::Ls { pane, json }) => {
                let pane = pane.or_else(calling_pane).ok_or_else(|| Fail::Other("bookmark ls needs --pane".into()))?;
                let req = conn.req();
                let ServerMsg::Bookmarks { bookmarks, .. } = conn.call(ClientMsg::BookmarkLs { req: Some(req), pane }, req).await? else {
                    return Err(Fail::Other("unexpected reply to bookmark ls".into()));
                };
                if json {
                    println!("{}", serde_json::to_string_pretty(&bookmarks).map_err(other)?);
                } else {
                    for b in &bookmarks {
                        println!("{}\t{}\t{:?}", b.title, b.url, b.origin);
                    }
                }
                Ok(())
            }
            Command::Title(TitleCommand::Ls { space, json }) => {
                let space = default_space(&mut conn, space)
                    .await?
                    .ok_or_else(|| Fail::Other("title ls needs --space".into()))?;
                let req = conn.req();
                let ServerMsg::TitleButtons { buttons, .. } = conn
                    .call(ClientMsg::TitleButtonLs { req: Some(req), space, pane: calling_pane() }, req)
                    .await?
                else {
                    return Err(Fail::Other("unexpected reply to title ls".into()));
                };
                if json {
                    println!("{}", serde_json::to_string_pretty(&buttons).map_err(other)?);
                } else {
                    for b in &buttons {
                        println!(
                            "{}\t{:?}\t{}\t{}{}",
                            b.id,
                            b.side,
                            if b.hidden { "hidden" } else { &b.icon },
                            b.tint.as_deref().unwrap_or(""),
                            b.badge.as_deref().map(|x| format!("\t{x}")).unwrap_or_default()
                        );
                    }
                }
                Ok(())
            }
            Command::Title(TitleCommand::Press { id, space }) => {
                let space = default_space(&mut conn, space)
                    .await?
                    .ok_or_else(|| Fail::Other("title press needs --space".into()))?;
                let req = conn.req();
                conn.call(ClientMsg::TitleButtonPress { req: Some(req), space, pane: calling_pane(), id }, req)
                    .await?;
                Ok(())
            }
            Command::Guidance(GuidanceCommand::Show { agent }) => {
                let req = conn.req();
                let voiced = agent.as_deref().is_none_or(|a| a == "claude" || a == "codex");
                let ServerMsg::Guidance { given, voice_line, voice_brief, .. } = conn
                    .call(ClientMsg::GuidanceLs { req: Some(req), agent }, req)
                    .await?
                else {
                    return Err(Fail::Other("unexpected reply to guidance show".into()));
                };
                print!("{given}");
                if voiced && !voice_line.is_empty() {
                    print!("\nWhile voice mode talks to a Claude or Codex agent, each of its turns also carries, hidden from the transcript:\n{voice_line}");
                }
                if voiced && !voice_brief.is_empty() {
                    print!("\nThe voice agent that speaks for it then is briefed:\n{voice_brief}");
                }
                Ok(())
            }
            Command::Guidance(GuidanceCommand::Path { agent }) => {
                let req = conn.req();
                let ServerMsg::GuidancePath { path, .. } = conn
                    .call(ClientMsg::GuidancePath { req: Some(req), agent }, req)
                    .await?
                else {
                    return Err(Fail::Other("unexpected reply to guidance path".into()));
                };
                println!("{path}");
                Ok(())
            }
            Command::Preset(command) => preset(&mut conn, command).await,
            Command::Config(ConfigCommand::Ls { space, json }) => {
                let space = default_space(&mut conn, space).await?;
                config_ls(&mut conn, space, json).await
            }
            Command::Config(ConfigCommand::Path { space, json }) => {
                let space = default_space(&mut conn, space).await?;
                config_path(&mut conn, space, json).await
            }
            Command::Config(ConfigCommand::Get { key, space, json }) => {
                let space = default_space(&mut conn, space).await?;
                config_get(&mut conn, key, space, json).await
            }
            Command::Config(ConfigCommand::Set {
                key,
                value,
                space,
                machine,
                json,
            }) => {
                let space = default_space(&mut conn, space).await?;
                config_set(&mut conn, key, value, space, machine, json).await
            }
            Command::Config(ConfigCommand::Homes { agent, path, json }) => {
                config_homes(&mut conn, agent, path, json).await
            }
            Command::Config(ConfigCommand::Watch { timeout, json }) => {
                config_watch(&mut conn, timeout, json).await
            }
            Command::Config(ConfigCommand::Unset {
                key,
                space,
                machine,
                json,
            }) => {
                let space = default_space(&mut conn, space).await?;
                config_unset(&mut conn, key, space, machine, json).await
            }
            Command::Artifact(ArtifactCommand::Refresh {
                pane,
                json,
                timeout,
            }) => artifact_refresh(&mut conn, pane, json, timeout).await,
            Command::Artifact(ArtifactCommand::State {
                pane,
                key,
                wait,
                timeout,
            }) => artifact_state(&mut conn, pane, key, wait, timeout).await,
            Command::Artifact(ArtifactCommand::Data { pane, file }) => {
                artifact_data(&mut conn, pane, file).await
            }
            Command::Artifact(ArtifactCommand::Builtin(command)) => builtin(&mut conn, command).await,
            Command::Artifact(ArtifactCommand::Files { update }) => page_files(&mut conn, update).await,
            Command::Artifact(ArtifactCommand::Show {
                name,
                scope,
                space,
                json,
            }) => {
                let space = default_space(&mut conn, space).await?;
                artifact_show(&mut conn, name, scope, space, json).await
            }
        }
    }
    .await;
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(fail) => {
            eprintln!("wheel: {fail}");
            ExitCode::from(fail.code())
        }
    }
}

#[cfg(test)]
mod given_space_tests {
    use super::given_space;

    #[test]
    fn an_empty_flag_or_variable_counts_as_unset() {
        let some = |s: &str| Some(s.to_string());
        assert_eq!(given_space(some("s1"), some("s2")), some("s1"));
        assert_eq!(given_space(some(""), some("s2")), some("s2"));
        assert_eq!(given_space(None, some("s2")), some("s2"));
        assert_eq!(given_space(some(""), some("")), None);
        assert_eq!(given_space(None, None), None);
    }
}

#[cfg(test)]
mod sentence_tests {
    #[test]
    fn streamed_speech_prints_each_sentence_once_it_ends() {
        let mut s = super::Sentences::default();
        assert!(s.push(1, "Checking the ", false).is_empty());
        assert_eq!(s.push(1, "build. It fail", false), ["Checking the build."]);
        assert_eq!(s.push(1, "ed on v1.2 too!\nNext", false), ["It failed on v1.2 too!"]);
        assert_eq!(s.push(1, "", true), ["Next"]);
        assert!(s.push(1, "", true).is_empty());
    }

    #[test]
    fn an_interrupted_turns_half_sentence_never_leads_the_next() {
        let mut s = super::Sentences::default();
        assert!(s.push(2, "Half of a", false).is_empty());
        assert_eq!(s.push(3, "New one.", true), ["New one."]);
    }
}

#[cfg(test)]
mod markdown_reference_tests {
    use super::markdown_references;

    #[test]
    fn finds_images_and_links_anywhere_in_a_line() {
        let text = "Plain ![a](one.png) mid-line and [doc](notes/r.pdf?x=1#p) too.\n\
                    ![](./two.png \"title\")\n\
                    [site](https://e.com/x.png) [mail](mailto:a@b.c) [up](../x.md) [abs](/etc/p) [top](#top)\n\
                    `![code](skip.png)` is code\n```\n![fenced](skip2.png)\n```\n";
        assert_eq!(
            markdown_references(text),
            vec![
                ("one.png".to_string(), true),
                ("notes/r.pdf".to_string(), false),
                ("two.png".to_string(), true),
            ]
        );
    }

    #[test]
    fn an_image_inside_a_link_is_an_image_and_the_link_target_is_a_link() {
        assert_eq!(
            markdown_references("[![a](b.png)](c.pdf)"),
            vec![("b.png".to_string(), true), ("c.pdf".to_string(), false)]
        );
    }

    #[test]
    fn an_image_and_a_link_to_one_file_count_as_an_image() {
        let text = "[big](p.png) then ![small](p.png)";
        assert_eq!(markdown_references(text), vec![("p.png".to_string(), true)]);
    }
}

#[cfg(test)]
mod patch_snapshot_tests {
    use super::{patched_paths, snapshot_of};

    #[test]
    fn takes_each_new_side_path_once_and_skips_deleted_and_escaping_ones() {
        let patch = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-x\n+y\n\
                     --- a/gone.rs\n+++ /dev/null\n\
                     --- old.txt\t2026-01-01\n+++ new.txt\t2026-01-02\n\
                     +++ b/../etc/passwd\n+++ b/src/a.rs\n";
        assert_eq!(patched_paths(patch), vec!["src/a.rs", "new.txt"]);
    }

    #[test]
    fn reads_utf8_files_under_the_root_and_skips_missing_binary_and_escaping_ones() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.rs"), "one\ntwo\n").unwrap();
        std::fs::write(root.join("bin"), [0xff, 0xfe]).unwrap();
        let outside = root.with_extension("outside");
        std::fs::write(&outside, "secret\n").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("key")).unwrap();
        let paths = ["src/a.rs", "bin", "missing", "key"].map(String::from);
        let got = snapshot_of(&root, &paths);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got["src/a.rs"], "one\ntwo\n");
    }
}

#[cfg(test)]
mod older_server_tests {
    use super::*;

    /// A wheeld older than `hello`: it refuses `hello` as a real one does and answers `status` with
    /// `reply` (its `req` filled in), then reads what it is sent.
    async fn server(reply: serde_json::Value) -> String {
        serving(reply, Hello::Unsupported).await.0
    }

    /// How a server answers `hello`.
    #[derive(Clone, Copy)]
    enum Hello {
        Knows,
        /// Names the op unsupported, under the request's `req`, as wheeld has since 2026-10-18.
        Unsupported,
        /// A serde "bad message" with no `req`, as an older wheeld answers any op it lacks.
        BadMessage,
    }

    /// A server answering `status`, or with `hello` too when it knows it, with `reply`; the
    /// ops it was sent arrive on the receiver.
    async fn serving(
        reply: serde_json::Value,
        hello: Hello,
    ) -> (String, tokio::sync::mpsc::UnboundedReceiver<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let (seen, ops) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(frame)) = ws.next().await {
                let Ok(text) = frame.into_text() else { continue };
                let request: serde_json::Value = serde_json::from_str(&text).unwrap();
                let op = request["op"].as_str().unwrap_or_default().to_string();
                let _ = seen.send(op.clone());
                let mut answer = match (op.as_str(), hello) {
                    ("hello", Hello::Unsupported) => serde_json::json!({
                        "ev": "error",
                        "message": "this wheeld doesn't support hello; it may be older than the client that sent it",
                    }),
                    ("hello", Hello::BadMessage) => serde_json::json!({
                        "ev": "error",
                        "message": "bad message: unknown variant `hello`, expected one of `status`, `log`",
                    }),
                    _ => reply.clone(),
                };
                if !matches!((op.as_str(), hello), ("hello", Hello::BadMessage)) {
                    answer["req"] = request["req"].clone();
                }
                ws.send(Message::Text(answer.to_string().into())).await.unwrap();
            }
        });
        (url, ops)
    }

    #[test]
    fn a_button_is_focus_close_or_a_label_and_its_command() {
        use wheel_proto::ToastButton;
        let parsed = |spec| super::toast_button(spec, None).ok();
        assert_eq!(parsed("focus"), Some(ToastButton::Focus));
        assert_eq!(parsed("close"), Some(ToastButton::Close));
        // Only the first `=` ends the label.
        assert_eq!(parsed("Run=A=1 make"), Some(ToastButton::Run { label: "Run".into(), command: "A=1 make".into(), dir: None, pane: None }));
        assert_eq!(parsed("open"), None);
    }

    #[tokio::test]
    async fn a_server_that_knows_hello_is_never_asked_for_its_status() {
        let (url, mut ops) = serving(
            serde_json::json!({
                "ev": "hello", "protocol": wheel_proto::PROTOCOL_VERSION,
                "compat": wheel_proto::COMPAT, "ops": wheel_proto::ops(),
            }),
            Hello::Knows,
        )
        .await;
        let mut conn = open(&url).await;
        conn.require_compatible_server().await.unwrap();
        drop(conn);
        let mut asked = Vec::new();
        while let Some(op) = ops.recv().await {
            asked.push(op);
        }
        assert_eq!(asked, ["hello"]);
    }

    #[tokio::test]
    async fn the_local_path_dials_this_machine_only() {
        let ok = super::local_addresses(Some("ws"), "127.0.0.1", 7420, "ws://127.0.0.1:7420/ws").await;
        assert_eq!(ok.unwrap(), ["127.0.0.1:7420".parse().unwrap()]);
        for (scheme, host) in [("ws", "192.168.1.5"), ("ws", "0.0.0.0"), ("wss", "127.0.0.1"), ("https", "localhost")] {
            let shown = format!("{scheme}://{host}:7420/ws");
            let Err(Fail::Connect(said)) = super::local_addresses(Some(scheme), host, 7420, &shown).await else {
                panic!("{shown} was allowed");
            };
            assert!(said.contains("--server"), "{said}");
        }
    }

    async fn open(url: &str) -> Conn {
        let dir = tempfile::tempdir().unwrap();
        let token = dir.path().join("token");
        std::fs::write(&token, "t").unwrap();
        Conn::open(url, Some(token)).await.unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn a_wheeld_that_never_takes_the_connection_times_out() {
        // The kernel finishes the TCP handshake; nothing ever answers the WebSocket one.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("token"), "t").unwrap();
        let err = Conn::open(&url, Some(dir.path().join("token"))).await.err().expect("it connected").to_string();
        assert!(err.contains("took no connection within 10s"), "{err}");
        drop(listener);
    }

    #[tokio::test]
    async fn frames_for_other_requests_do_not_extend_a_calls_wait() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _ = ws.next().await;
            // Chatter under someone else's req every second, never the answer.
            loop {
                let other = serde_json::json!({ "ev": "ok", "req": 999 }).to_string();
                if ws.send(Message::Text(other.into())).await.is_err() {
                    return;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        // Connected on the real clock: a paused one would jump past the connect limit while the
        // handshake waits on the socket.
        let mut conn = open(&url).await;
        tokio::time::pause();
        let started = tokio::time::Instant::now();
        let err = conn
            .call(ClientMsg::Status { req: Some(1) }, 1)
            .await
            .expect_err("a reply arrived")
            .to_string();
        assert!(err.contains("no reply from daemon within 10s"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(11), "waited {:?}", started.elapsed());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_flood_of_frames_for_other_requests_does_not_hold_a_call_past_its_wait() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _ = ws.next().await;
            let other = serde_json::json!({ "ev": "ok", "req": 999 }).to_string();
            while ws.send(Message::Text(other.clone().into())).await.is_ok() {}
        });
        let mut conn = open(&url).await;
        let started = std::time::Instant::now();
        let err = conn
            .call_within(ClientMsg::Status { req: Some(1) }, 1, Duration::from_secs(1))
            .await
            .expect_err("a reply arrived")
            .to_string();
        assert!(err.contains("no reply from daemon within 1s"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(3), "waited {:?}", started.elapsed());
    }

    #[tokio::test]
    async fn a_wheeld_that_answers_hello_with_a_bad_message_and_no_req_is_asked_its_status() {
        let (url, _ops) = serving(
            serde_json::json!({ "ev": "status", "protocol": 3, "spaces": [] }),
            Hello::BadMessage,
        )
        .await;
        let mut conn = open(&url).await;
        let started = std::time::Instant::now();
        let err = conn.require_compatible_server().await.unwrap_err().to_string();
        assert!(err.contains("compatibility level 0"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5), "waited out the timeout: {err}");
    }

    #[tokio::test]
    async fn restart_reaches_a_wheeld_at_another_level_past_frames_it_cannot_decode() {
        assert!(!checks_level(&Command::Restart { staged: false }));
        assert!(!checks_level(&Command::Restart { staged: true }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let (seen, mut ops) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(frame)) = ws.next().await {
                let Ok(text) = frame.into_text() else { continue };
                let request: serde_json::Value = serde_json::from_str(&text).unwrap();
                let _ = seen.send(request["op"].as_str().unwrap_or_default().to_string());
                // An event from another level first, then the acknowledgement.
                let event = serde_json::json!({ "ev": "from_another_level", "x": 1 });
                ws.send(Message::Text(event.to_string().into())).await.unwrap();
                let ok = serde_json::json!({ "ev": "ok", "req": request["req"] });
                ws.send(Message::Text(ok.to_string().into())).await.unwrap();
            }
        });
        let mut conn = open(&url).await;
        conn.restart(false).await.unwrap();
        conn.restart(true).await.unwrap();
        drop(conn);
        let mut asked = Vec::new();
        while let Some(op) = ops.recv().await {
            asked.push(op);
        }
        assert_eq!(asked, ["server_reexec", "server_update"]);
    }

    #[tokio::test]
    async fn status_reads_a_wheeld_at_another_level_whose_body_this_build_cannot_decode() {
        assert!(!checks_level(&Command::Status { json: false }));
        let url = server(serde_json::json!({
            "ev": "status", "protocol": 3, "compat": 8,
            "spaces": [{"id": "s1", "panes": [{"kind": "agent"}]}],
        }))
        .await;
        let mut conn = open(&url).await;
        status(&mut conn).await.unwrap();
    }

    #[tokio::test]
    async fn a_restart_the_wheeld_refuses_says_why() {
        let url = server(serde_json::json!({
            "ev": "error", "message": "wheeld is restarted from the machine it runs on",
        }))
        .await;
        let mut conn = open(&url).await;
        let err = conn.restart(false).await.unwrap_err().to_string();
        assert!(err.contains("restarted from the machine it runs on"), "{err}");
    }

    #[tokio::test]
    async fn a_server_at_an_older_level_is_refused_naming_what_changed_not_a_decode_error() {
        // A status from before levels, with a body this command could not decode.
        let url = server(serde_json::json!({
            "ev": "status", "protocol": 3,
            "spaces": [{"id": "s1", "panes": [{"kind": "agent"}]}],
        }))
        .await;
        let mut conn = open(&url).await;
        let err = conn.require_compatible_server().await.unwrap_err().to_string();
        assert!(err.contains("This Wheel needs a newer wheeld"), "{err}");
        assert!(err.contains("compatibility level 0"), "{err}");
        assert!(err.contains("lists the operations it handles"), "{err}");
        assert!(err.contains("restart wheeld"), "{err}");
    }

    #[tokio::test]
    async fn an_older_server_lacking_an_op_serves_the_rest_and_refuses_only_that_op() {
        let ops: Vec<&str> = wheel_proto::ops()
            .iter()
            .copied()
            .filter(|op| *op != "pane_reload")
            .collect();
        let url = server(serde_json::json!({
            "ev": "status", "protocol": wheel_proto::PROTOCOL_VERSION - 1,
            "compat": wheel_proto::COMPAT, "ops": ops,
        }))
        .await;
        let mut conn = open(&url).await;
        conn.require_compatible_server().await.unwrap();
        let err = conn
            .send(&ClientMsg::PaneReload {
                req: Some(9),
                pane: "p1".into(),
                set: Default::default(),
                unset: vec![],
            })
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("does not handle `pane_reload`"), "{err}");
        conn.send(&ClientMsg::Status { req: Some(10) }).await.unwrap();
    }
}

#[cfg(test)]
mod strip_text_tests {
    #[test]
    fn the_strip_line_has_each_metered_window_and_says_stale() {
        let board: wheel_proto::UsageBoard = serde_json::from_str(r#"{"agents": [{"accounts": [{"dirs": ["/h/.claude"], "id": "a1", "name": ".claude", "usage": {"age_secs": 900, "kind": "stale", "reading": {"billing": "Max", "extra_usage": false, "read_at": 1, "windows": [{"id": "weekly", "label": "Weekly", "length_secs": 604800, "pct": 62.0, "resets_at": "2026-12-02T07:00:00+00:00"}]}, "source": "s", "why": "old"}}], "id": "claude", "name": "Claude", "readable": true, "shown": true}, {"accounts": [], "id": "codex", "name": "Codex", "readable": false, "shown": true, "why": "not detected"}], "meters": [{"agent": "claude", "level": "meter", "window": "5h"}, {"agent": "claude", "level": "full", "window": "weekly"}], "labels": []}"#).unwrap();
        let line = super::strip_text(&board);
        assert_eq!(line, "\x1b[2mClaude\x1b[0m \x1b[2m▮▮▮▯▯\x1b[0m \x1b[2m62%\x1b[0m \x1b[2mweekly\x1b[0m \x1b[2mstale\x1b[0m   \x1b[2mCodex: not detected\x1b[0m");
    }
}
