//! The servers this app knows (ADR-0057): this Mac's wheeld first, then each enabled paired one,
//! each read through a subscription of its own on the app's one connection to it: whether it is
//! up, its host's name, colour and platform and its sessions. The session menu groups by it, New Session on a server asks that server, and Add
//! Server… pairs through it. A window asks it for work through `ask`, since a window's own
//! handlers hold no `App`.

use crate::daemon::{self, Endpoint, Event, Outbox};
use crate::restart::Restart;
use crate::{header, layout, servers};
use anyhow::{Result, anyhow};
use futures::{StreamExt as _, channel::mpsc};
use gpui::{App, Task};
use std::{cell::RefCell, collections::HashMap, time::Duration};
use wheel_proto::{ClientMsg, PaneStatus, ServerMsg};

/// How long a New Session asked on another server waits for its `created`.
const NEW_SESSION_WAIT: Duration = Duration::from_secs(15);

/// One server as the menus draw it.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// `Endpoint::server()`: `local`, or a paired server's id.
    pub key: String,
    /// What `wheel --server` takes and panes are routed by: the id a paired server is listed under,
    /// and the `host.id` this Mac's wheeld reports. Empty until its first `status`.
    pub id: String,
    pub name: String,
    /// The `host.color` it reported, a macOS system colour's name.
    pub color: Option<String>,
    /// `<os>_<arch>`, such as `darwin_arm64`.
    pub platform: String,
    /// The `host.icon` it reported: a name from `server.icon`, empty for none.
    pub icon: String,
    pub up: bool,
    /// Its restart, the one record every surface draws.
    pub restart: Restart,
    /// The window that pressed Restart Server, which shows the restart notice whichever server it shows.
    pub asked: Option<String>,
    /// Whether this app may run the version a deploy staged on the server (`server_update`: the
    /// connection is its own machine's, over ssh, and wheeld stages versions), and if so whether
    /// that version differs from the one running.
    pub update: Option<bool>,
    /// A try to open the link has failed since it was last up.
    pub failed: bool,
    /// The server refused this app's credential, which only pairing again replaces.
    pub unpaired: bool,
    /// The (wheeld, app) compatibility levels while they differ.
    pub behind: Option<(u32, u32)>,
    /// The `host.source` it reported: the code its wheeld runs.
    pub source: String,
    /// (id, name) of each session, in wheeld's order.
    pub sessions: Vec<(String, String)>,
    /// (session id, its tabs in order).
    pub tabs: Vec<(String, Vec<Tab>)>,
}

/// One space as the sidebar draws its tab.
#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub id: String,
    pub name: String,
    /// A tile per pane it shows, in order.
    pub tiles: Vec<header::Tile>,
    pub status: Option<PaneStatus>,
    /// Every pane it holds, by id.
    pub panes: Vec<String>,
}

impl Tab {
    pub fn of(space: &layout::Space) -> Self {
        Self { id: space.id.clone(), name: space.name.clone(), tiles: space.shown().map(header::tile).collect(), status: space.status.clone(), panes: space.all().map(|l| l.id.clone()).collect() }
    }
    /// Whether one of its panes makes sound where it is not shown; `server` is the space's.
    pub fn sounds(&self, server: &str) -> bool {
        crate::sound::any(server, self.panes.iter().map(String::as_str))
    }
}

impl Group {
    /// The server is down: its tabs stay listed, and no status it last reported still holds.
    fn lose_link(&mut self) {
        self.up = false;
        self.tabs.iter_mut().flat_map(|(_, tabs)| tabs).for_each(|t| t.status = None);
    }
    /// The SF Symbol that marks the server: the one `server.icon` names, else a Mac or a rack by platform.
    pub fn icon(&self) -> &'static str {
        match self.icon.as_str() {
            "laptop" => "laptopcomputer",
            "rack" => "server.rack",
            "desktop" => "desktopcomputer",
            "tower" => "pc",
            "cloud" => "cloud",
            "globe" => "globe",
            "house" => "house",
            "bolt" => "bolt",
            _ if self.platform.starts_with("linux") => "server.rack",
            _ => "laptopcomputer",
        }
    }
}

/// What a window asks the directory to do.
pub enum Ask {
    /// Show `session` of `server` in `window`, switching the window's connection when it is another server's.
    Switch { window: String, server: String, session: String },
    /// `Switch`, landing on `space` of that session.
    Show { window: String, server: String, session: String, space: String },
    /// Show the pane `pane` of the server whose id is `server_id` in `window`: its space, and the pane with the keyboard.
    ShowPane { window: String, server_id: String, pane: String },
    /// Make a session on `server` and show it in `window`.
    NewSession { window: String, server: String },
    /// Put `session` of `server` at `index` among its sessions.
    Reorder { server: String, session: String, index: usize },
    /// Pair with the server `wheel remote pair`'s `code` names, dialling `address`, when given, in
    /// place of the code's own; `window` hears how it went.
    Pair { window: String, attempt: u64, code: String, address: Option<String> },
    /// Add the host at `url`, an ssh:// login or a tailnet address; `window` hears how it went.
    Add { window: String, attempt: u64, url: String },
    /// Take `server` off the app's list; the list's watcher drops its connection.
    Remove { server: String },
    /// Turn `server` on or off in the app's list; the list's watcher connects or drops it.
    SetEnabled { server: String, enabled: bool },
    /// Drop `server`'s connection and dial it again.
    Reconnect { server: String },
    /// Dial `server`, which is down, at once; `window` hears a try that fails.
    Redial { window: String, server: String },
    /// Run the version a deploy staged on `server` (`server_update`); `window` hears a refusal.
    Update { window: String, server: String },
    /// Restart Server was run on this Mac's wheeld.
    Restarting,
    /// A window showing `server` has its agents attached again.
    Resumed { server: String },
    /// The restart command for this Mac's wheeld failed.
    RestartFailed,
    /// Restart a remote `server` again after a restart that failed.
    Retry { window: String, server: String },
    /// A failed restart's notice was closed.
    ForgetRestart { server: String },
}

struct Entry {
    group: Group,
    endpoint: Endpoint,
    out: Outbox,
    spaces: Vec<layout::Space>,
    layout_sessions: Vec<layout::Session>,
    /// The window whose Retry is being tried.
    redialled_by: Option<String>,
    /// `session_new` requests in flight: req, the window that asked.
    pending: Vec<(u64, String)>,
    /// `server_update` requests in flight: req, the window that asked.
    updating: Vec<(u64, String)>,
    /// The source a remote Restart Server set out to replace; answering on it again is a rollback.
    updating_from: Option<String>,
    next_req: u64,
    /// The `host.id` of its last `status`, so a paired server that reports another is logged once.
    reported: String,
    /// This link was told the app can send feeds.
    feeds_offered: bool,
    /// Feeds of this server that pane scripts on other servers read (`wheel.remote`).
    relays: Vec<Relay>,
    /// `plugin_action`s sent for those panes and not answered yet: req, who asked, the action.
    relay_actions: Vec<(u64, Reader)>,
    _pump: Task<()>,
}

/// A pane script on another server that reads this one through the directory: the window and the
/// server of the client that runs it, and its pane.
#[derive(Clone, Debug, PartialEq)]
pub struct Reader {
    pub window: String,
    pub home: String,
    pub pane: String,
}

/// One feed read for a `Reader`: the plugin address it is read as, the feed and its params, the
/// params the script gave `wheel.remote`, and the `req` of the subscribe in flight.
struct Relay {
    reader: Reader,
    address: String,
    feed: String,
    params: serde_json::Value,
    asked: serde_json::Value,
    req: Option<u64>,
}

/// What a relay hands its reader.
enum Handed {
    Feed { asked: serde_json::Value, value: Option<serde_json::Value>, patch: Option<serde_json::Value>, stale: bool },
    FeedFailed { asked: serde_json::Value, message: String },
    Action(Result<serde_json::Value, String>),
}

thread_local! {
    /// Whether the app runs hidden, for a window a command opens.
    static HIDDEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static ENTRIES: RefCell<Vec<Entry>> = RefCell::default();
    static ASKS: RefCell<Option<mpsc::UnboundedSender<Ask>>> = RefCell::default();
    /// Watches the server list's folder for as long as the app runs.
    static WATCHER: RefCell<Option<notify::RecommendedWatcher>> = RefCell::default();
    /// Every client by its window and server, a window drawn alone for a shot included, so a
    /// relayed read reaches its pane wherever that pane is drawn.
    static CLIENTS: RefCell<HashMap<(String, String), gpui::WeakEntity<crate::view::Client>>> = RefCell::default();
}

/// Note the client of window `window` on server `home`, whose readers relays hand to.
pub fn register_client(window: &str, home: &str, client: gpui::WeakEntity<crate::view::Client>) {
    CLIENTS.with(|c| c.borrow_mut().insert((window.to_owned(), home.to_owned()), client));
}

fn log(line: String) {
    eprintln!("wheel-gpui: directory: {line}");
}

/// Start the directory on this Mac's wheeld and every enabled paired one, and the task that runs
/// what windows ask.
pub fn start(cx: &mut App, local: Endpoint, hidden: bool) {
    HIDDEN.set(hidden);
    let (asks, mut asked) = mpsc::unbounded();
    ASKS.with(|a| *a.borrow_mut() = Some(asks));
    add(cx, local, "This Mac".into());
    sync(cx);
    watch(cx);
    cx.spawn(async move |cx| {
        while let Some(ask) = asked.next().await {
            cx.update(|cx| run(cx, ask));
        }
    })
    .detach();
}

/// Match the directory to the server list: connect to each enabled server not listed yet, drop
/// each listed remote that was removed or turned off, and take each label.
fn sync(cx: &mut App) {
    // A list that cannot be read (a hand edit half done) is not an empty one: keep every server.
    let list = match servers::read(&servers::default_file()) {
        Ok(list) => list,
        Err(e) => return log(format!("server list not read, servers unchanged: {e:#}")),
    };
    let wanted = |key: &str| key == crate::daemon::LOCAL || list.iter().any(|s| s.enabled && s.id == key);
    let mut cut: Vec<(String, Reader, serde_json::Value)> = vec![];
    let gone: Vec<String> = ENTRIES.with(|e| {
        let mut entries = e.borrow_mut();
        let gone = entries.iter().filter(|e| !wanted(&e.group.key)).map(|e| e.group.key.clone()).collect();
        // The panes reading a server that leaves the list hear that it left.
        for entry in entries.iter().filter(|e| !wanted(&e.group.key)) {
            cut.extend(entry.relays.iter().map(|r| (entry.group.key.clone(), r.reader.clone(), r.asked.clone())));
        }
        entries.retain(|e| wanted(&e.group.key));
        for entry in entries.iter_mut() {
            if let Some(server) = list.iter().find(|s| s.id == entry.group.key) {
                entry.group.name = server.label.clone();
            }
        }
        gone
    });
    for key in &gone {
        let why = if list.iter().any(|s| &s.id == key) { "this server was turned off in the app" } else { "this server was removed from the app" };
        log(format!("server {key}: {why}; dropped"));
        crate::close_connection(key, why);
    }
    for (key, reader, asked) in cut {
        hand(cx, &key, reader, Handed::FeedFailed { asked, message: format!("{key} was taken off this app's servers") });
    }
    if !gone.is_empty() {
        serve_servers(cx);
    }
    // A server listed already keeps its connection, so its Keychain credential is not read again.
    let listed = |id: &str| ENTRIES.with(|e| e.borrow().iter().any(|e| e.group.key == id));
    for server in list.iter().filter(|s| s.enabled && !listed(&s.id)) {
        match servers::endpoint(server, None) {
            Ok(endpoint) => add(cx, endpoint, server.label.clone()),
            Err(e) => log(format!("server {} ({}): no endpoint: {e:#}", server.id, server.label)),
        }
    }
    crate::refresh_windows(cx);
}

/// Run [`sync`] whenever the server list's file changes, whoever wrote it (`wheel server app`,
/// another window's Add Remote Host).
fn watch(cx: &mut App) {
    use notify::Watcher as _;
    let file = servers::default_file();
    let Some(dir) = file.parent().map(std::path::Path::to_path_buf) else { return };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log(format!("server list folder {}: {e}", dir.display()));
        return;
    }
    let (changed, mut heard) = mpsc::unbounded::<()>();
    let name = file.file_name().map(std::ffi::OsStr::to_os_string);
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|event| event.paths.iter().any(|p| p.file_name() == name.as_deref())) {
            let _ = changed.unbounded_send(());
        }
    });
    let mut watcher = match watcher {
        Ok(watcher) => watcher,
        Err(e) => return log(format!("watching the server list: {e}")),
    };
    if let Err(e) = watcher.watch(&dir, notify::RecursiveMode::NonRecursive) {
        return log(format!("watching {}: {e}", dir.display()));
    }
    WATCHER.with(|w| *w.borrow_mut() = Some(watcher));
    cx.spawn(async move |cx| {
        while heard.next().await.is_some() {
            // One write is several events: take them all, then read the list once.
            while heard.try_recv().is_ok() {}
            cx.update(sync);
        }
    })
    .detach();
}

/// Catch what windows ask of the directory, for a check that runs none.
#[cfg(test)]
pub fn capture_asks() -> mpsc::UnboundedReceiver<Ask> {
    let (asks, asked) = mpsc::unbounded();
    ASKS.with(|a| *a.borrow_mut() = Some(asks));
    asked
}

/// Hand `ask` to the directory; it runs once the window's handler returns.
pub fn ask(ask: Ask) {
    ASKS.with(|a| {
        if let Some(asks) = a.borrow().as_ref() {
            let _ = asks.unbounded_send(ask);
        }
    });
}

/// Every server, this Mac's first.
pub fn groups() -> Vec<Group> {
    ENTRIES.with(|e| e.borrow().iter().map(|e| e.group.clone()).collect())
}

/// Every pane of every server that is up and has said its id, as the `@` picker offers them.
pub fn panes() -> Vec<crate::pane_mention::Candidate> {
    // The sidebar lists one server's sessions before the next's, so the server leads the order.
    ENTRIES.with(|e| e.borrow().iter().filter(|e| e.group.up && !e.group.id.is_empty()).enumerate().flat_map(|(server, e)| {
        candidates(&e.group, &e.spaces, &e.layout_sessions).into_iter().map(move |mut c| {
            c.entry.order = server as u64 * SPACES_PER_SERVER + c.order.min(SPACES_PER_SERVER - 1);
            c
        })
    }).collect())
}

const SPACES_PER_SERVER: u64 = 100_000;

/// The panes of `spaces` on `group`'s server.
pub fn candidates(group: &Group, spaces: &[layout::Space], sessions: &[layout::Session]) -> Vec<crate::pane_mention::Candidate> {
    let sidebar: Vec<&String> = sessions.iter().flat_map(|s| &s.spaces).collect();
    spaces.iter().flat_map(|space| space.all().map({ let sidebar = &sidebar; move |leaf| crate::pane_mention::Candidate { tile: header::tile(leaf), entry: crate::pane_mention::PaneEntry {
        server_key: group.key.clone(),
        server_id: group.id.clone(),
        server_name: group.name.clone(),
        space_id: space.id.clone(),
        space_name: space.name.clone(),
        session_name: sessions.iter().find(|s| s.spaces.contains(&space.id)).map(|s| s.name.clone()).unwrap_or_default(),
        order: sidebar.iter().position(|id| **id == space.id).map_or(u64::MAX, |i| i as u64),
        pane: leaf.id.clone(),
        name: leaf.name.clone().or_else(|| leaf.title.clone()).unwrap_or_else(|| leaf.label.clone()),
        kind: leaf.kind.clone(),
        agent: leaf.agent.clone().filter(|_| leaf.kind == "agent"),
        program: leaf.program.as_ref().map(|p| p.name.clone()).or_else(|| leaf.harness.clone()).unwrap_or_default(),
        folder: space.dirs.get(&leaf.id).cloned().unwrap_or_default(),
    } } })).collect()
}

/// Every agent on every server that is up, most in need first (`agent_list::across`).
pub fn agents() -> Vec<wheel_gpui_core::agent_list::ServerAgent> {
    ENTRIES.with(|e| {
        let entries = e.borrow();
        wheel_gpui_core::agent_list::across(entries.iter().filter(|e| e.group.up).map(|e| (e.group.key.as_str(), e.group.name.as_str(), &e.spaces[..])))
    })
}

/// How many servers the app knows; the menus group by server only when it is more than one.
pub fn count() -> usize {
    ENTRIES.with(|e| e.borrow().len())
}

/// Subscribe to `endpoint`'s wheeld and list it; a server already listed keeps its entry.
fn add(cx: &mut App, endpoint: Endpoint, name: String) {
    let key = endpoint.server().to_owned();
    if ENTRIES.with(|e| e.borrow().iter().any(|e| e.group.key == key)) {
        log(format!("server {key} is listed already; its connection stays"));
        return;
    }
    let (out, mut incoming) = crate::connection(&endpoint).subscribe_directory();
    let held = key.clone();
    let pump = cx.spawn(async move |cx| {
        while let Some(event) = incoming.next().await {
            cx.update(|cx| on_event(cx, &held, event));
        }
    });
    log(format!("server {key} ({name}): connecting to {}", endpoint.url()));
    let group = Group { key, id: String::new(), name, color: None, platform: String::new(), icon: String::new(), up: false, restart: Default::default(), asked: None, update: None, failed: false, unpaired: false, behind: None, source: String::new(), sessions: vec![], tabs: vec![] };
    ENTRIES.with(|e| e.borrow_mut().push(Entry { group, endpoint, out, spaces: vec![], layout_sessions: vec![], pending: vec![], updating: vec![], updating_from: None, redialled_by: None, next_req: 100, reported: String::new(), feeds_offered: false, relays: vec![], relay_actions: vec![], _pump: pump }));
    crate::refresh_windows(cx);
}

/// One event from `key`'s wheeld. Windows redraw only when what the menus draw changed.
fn on_event(cx: &mut App, key: &str, event: Event) {
    let mut handed: Vec<(Reader, Handed)> = vec![];
    let mut made: Option<(String, String)> = None;
    let mut failed: Option<(String, String)> = None;
    let shown = crate::window_shows(cx, key);
    let mut owed = None;
    let mut programs_only = false;
    let changed = ENTRIES.with(|e| {
        let mut entries = e.borrow_mut();
        let Some(entry) = entries.iter_mut().find(|e| e.group.key == key) else { return false };
        let before = entry.group.clone();
        match event {
            Event::Up(endpoint) => {
                log(format!("server {key}: up"));
                entry.endpoint = *endpoint;
                entry.group.up = true;
                entry.group.restart.up(now_ms());
                entry.group.failed = false;
                entry.group.unpaired = false;
                entry.group.behind = None;
                entry.redialled_by = None;
                entry.feeds_offered = false;
                // wheeld forgot every offer and subscription with the old socket. The app offers
                // here, once per wheeld, so one no window shows still has its panes pictured and
                // takes `wheel window` commands.
                send(entry, &ClientMsg::RenderOffer { kind: wheel_proto::ClientKind::Mac });
                send(entry, &ClientMsg::WindowOffer {});
                for i in 0..entry.relays.len() {
                    subscribe_relay(entry, i);
                }
            }
            Event::Down(reason) => {
                crate::view::drop_alone_feeds(key);
                if entry.group.up {
                    log(format!("server {key}: down: {reason}"));
                }
                entry.group.lose_link();
                entry.group.unpaired = reason == crate::daemon::PAIR_AGAIN;
                entry.group.behind = None;
                entry.group.restart.down();
                lose_relays(entry, &mut handed);
            }
            Event::Failed(why) => {
                entry.group.failed = true;
                if let Some(window) = entry.redialled_by.take() {
                    log(format!("server {key}: retry from window {window} failed: {why}"));
                    failed = Some((window, format!("Could not connect to {}: {why}", entry.group.name)));
                }
            }
            Event::Incompatible { server, client } => {
                log(format!("server {key}: at compatibility level {server}, this app at {client}"));
                entry.group.lose_link();
                entry.group.failed = false;
                entry.redialled_by = None;
                entry.group.behind = Some((server, client));
                lose_relays(entry, &mut handed);
            }
            Event::Refused { op } => log(format!("server {key}: refused `{op}`")),
            asked @ (Event::DrawAlone { .. } | Event::Inspect { .. }) => owed = Some(Owed::Page(asked)),
            Event::Message(message) => {
                relay_message(entry, &message, &mut handed);
                match message.as_ref() {
                    // The directory draws no pane: a window that does answers, else one draws it alone.
                    ServerMsg::RenderPane { id, .. } => send(entry, &ClientMsg::RenderRefused { id: *id, message: "not shown".into() }),
                    ServerMsg::WindowRequest { id, command } => owed = Some(Owed::Window(*id, command.clone())),
                    // Asked here only once no window can send the pane: it is fed drawn alone.
                    ServerMsg::FeedStart { .. } | ServerMsg::FeedStop { .. } | ServerMsg::FeedInput { .. } => owed = Some(Owed::Feed(message.clone())),
                    // `feed_offer` waits for the status that says wheeld knows it.
                    ServerMsg::Status { .. } if !entry.feeds_offered && message.offer().is_some_and(|o| o.has("feed_offer")) => {
                        entry.feeds_offered = true;
                        send(entry, &ClientMsg::FeedOffer {});
                    }
                    _ => {}
                }
                if let ServerMsg::Status { host, .. } = message.as_ref() {
                    if !host.name.is_empty() {
                        entry.group.name = host.name.clone();
                    }
                    // A paired wheeld that reports another server's id must not be taken for it.
                    let id = if key == daemon::LOCAL { &host.id } else { key };
                    if entry.reported != host.id {
                        entry.reported = host.id.clone();
                        if host.id != *id {
                            log(format!("server {key}: its status reports id {:?}; keeping {key}", host.id));
                        }
                    }
                    entry.group.id = id.to_owned();
                    entry.group.color = Some(host.color.clone()).filter(|c| !c.is_empty());
                    entry.group.platform = host.platform.clone();
                    entry.group.icon = host.icon.clone();
                    entry.group.source = host.source.clone();
                    let updates = entry.endpoint.manages() && message.offer().is_some_and(|o| o.has("server_update"));
                    entry.group.update = host.staged.as_ref().filter(|_| updates).map(|staged| *staged != host.source);
                    // Not `staged`: the rollback points it back at the old version before wheeld answers.
                    if entry.updating_from.as_deref() == Some(host.source.as_str()) {
                        entry.group.restart.kept_old_version();
                    }
                }
                // A stop this app asked for is a stop, not a restart.
                if matches!(message.as_ref(), ServerMsg::Stopping) && !(key == daemon::LOCAL && crate::view::stop_asked()) {
                    log(format!("server {key}: stopping; drawn as restarting"));
                    entry.group.restart.stopping(now_ms());
                }
                if let Some(mut layout) = layout::parse_layout(&message) {
                    if matches!(message.as_ref(), ServerMsg::Spaces { .. }) {
                        layout.keep_statuses(&entry.spaces);
                    }
                    programs_only = entry.layout_sessions == layout.sessions && layout::only_programs_differ(&entry.spaces, &layout.spaces);
                    entry.group.sessions = layout.sessions.iter().map(|s| (s.id.clone(), s.name.clone())).collect();
                    entry.layout_sessions = layout.sessions;
                    entry.spaces = layout.spaces;
                    entry.group.tabs = tabs(&entry.layout_sessions, &entry.spaces);
                    // With no window on this server, its layout answering is all there is to wait for.
                    if !shown {
                        entry.group.restart.resumed(now_ms());
                    }
                }
                if let ServerMsg::StatusChanged { space, pane, status, space_status } = message.as_ref() {
                    layout::apply_status(&mut entry.spaces, space, pane.as_deref(), status.clone(), space_status.clone());
                    entry.group.tabs = tabs(&entry.layout_sessions, &entry.spaces);
                }
                match message.as_ref() {
                    ServerMsg::Created { req, id, .. } => {
                        if let Some(i) = entry.pending.iter().position(|(r, _)| r == req) {
                            let (_, window) = entry.pending.remove(i);
                            log(format!("server {key}: made session {id} for window {window}"));
                            made = Some((window, id.clone()));
                        }
                    }
                    ServerMsg::Error { req: Some(req), message, .. } => {
                        if let Some(i) = entry.pending.iter().position(|(r, _)| r == req) {
                            let (_, window) = entry.pending.remove(i);
                            log(format!("server {key}: New Session for window {window} failed: {message}"));
                            failed = Some((window, format!("New Session on {} failed: {message}", entry.group.name)));
                        }
                        if let Some(i) = entry.updating.iter().position(|(r, _)| r == req) {
                            let (_, window) = entry.updating.remove(i);
                            log(format!("server {key}: Restart Server for window {window} refused: {message}"));
                            entry.group.restart.clear();
                            failed = Some((window, format!("Restart Server on {} refused: {message}", entry.group.name)));
                        }
                    }
                    ServerMsg::Ok { req } => entry.updating.retain(|(r, _)| r != req),
                    _ => {}
                }
            }
        }
        // Its agents went with the old server: no row keeps a spinner.
        if entry.group.restart.stopped() && !before.restart.stopped() {
            layout::clear_statuses(&mut entry.spaces);
            entry.group.tabs = tabs(&entry.layout_sessions, &entry.spaces);
        }
        forget_asker(&mut entry.group);
        // The tabs carry terminals' tiles; anything else about the server redraws the windows whole.
        programs_only = programs_only && Group { tabs: entry.group.tabs.clone(), ..before.clone() } == entry.group;
        before != entry.group
    });
    if let Some(owed) = owed {
        answer(cx, key, owed);
    }
    if let Some((window, session)) = made {
        switch(cx, &window, key, &session);
    }
    if let Some((window, message)) = failed {
        tell(cx, &window, key, message);
    }
    if changed {
        settle(cx, key.to_owned());
    }
    for (reader, what) in handed {
        hand(cx, key, reader, what);
    }
    if changed {
        if programs_only { crate::redraw_window_tiles(cx) } else { crate::refresh_windows(cx) }
        serve_servers(cx);
    }
}

/// What `key`'s wheeld asked of the app, run once the entries are free: it opens and reads windows.
enum Owed {
    Page(Event),
    Window(u64, wheel_proto::WindowCommand),
    Feed(Box<ServerMsg>),
}

fn answer(cx: &mut App, key: &str, owed: Owed) {
    let Some((endpoint, out, sessions, spaces)) = ENTRIES.with(|e| e.borrow().iter().find(|e| e.group.key == key).map(|e| (e.endpoint.clone(), e.out.clone(), e.layout_sessions.clone(), e.spaces.clone()))) else { return };
    let drawer = |cx: &App, pane: &str| crate::view::Drawer { endpoint: endpoint.clone(), out: out.clone(), size: crate::view::unshown_size(cx, &spaces, pane) };
    match owed {
        Owed::Page(Event::DrawAlone { id, pane, full }) => {
            let drawer = drawer(cx, &pane);
            crate::view::draw_alone(cx, drawer, id, pane, full);
        }
        Owed::Page(Event::Inspect { id, pane, action, arg }) => {
            let drawer = drawer(cx, &pane);
            crate::view::inspect(cx, drawer, id, pane, action, arg);
        }
        Owed::Page(_) => {}
        Owed::Feed(message) => {
            let pane = match message.as_ref() {
                ServerMsg::FeedStart { pane, .. } => pane.as_str(),
                _ => "",
            };
            let drawer = drawer(cx, pane);
            crate::view::feed_alone(cx, drawer, &message);
        }
        Owed::Window(id, command) => {
            let asked = crate::Asked { endpoint, sessions, spaces, hidden: HIDDEN.get() };
            let answer = match crate::run_window_command(cx, asked, &command) {
                Ok(data) => {
                    log(format!("server {key}: window command {command:?} answered: {data}"));
                    ClientMsg::WindowAnswer { id, data: Some(data), error: None }
                }
                Err(error) => {
                    log(format!("server {key}: window command {command:?} refused: {error}"));
                    ClientMsg::WindowAnswer { id, data: None, error: Some(error) }
                }
            };
            let _ = out.send(crate::daemon::frame(&answer));
        }
    }
}

/// The servers a pane script on `home` reads as `wheel.servers`: this app's list, in its order.
pub fn servers_value(home: &str) -> serde_json::Value {
    ENTRIES.with(|e| {
        serde_json::Value::Array(
            e.borrow()
                .iter()
                .map(|e| serde_json::json!({"server": e.group.key, "name": e.group.name, "up": e.group.up, "here": e.group.key == home}))
                .collect(),
        )
    })
}

/// Give every pane that reads `wheel.servers` the list as it is now.
fn serve_servers(cx: &mut App) {
    for (_, handle) in crate::window_handles() {
        let clients: Vec<_> = handle.shown(cx).ok().into_iter().chain(handle.others(cx)).collect();
        for client in clients {
            client.update(cx, |c, cx| {
                if c.serve_servers() {
                    cx.notify();
                }
            });
        }
    }
}

/// Read `feed` with `params` on server `server` for `reader`, as plugin address `address`;
/// `asked` is what the script gave `wheel.remote`. Read again once the server's link is up.
pub fn relay_subscribe(server: &str, reader: Reader, address: String, feed: String, params: serde_json::Value, asked: serde_json::Value) -> Result<(), String> {
    ENTRIES.with(|e| {
        let mut entries = e.borrow_mut();
        let entry = entries.iter_mut().find(|e| e.group.key == server).ok_or_else(|| format!("this app is not connected to a server {server}"))?;
        entry.relays.retain(|r| !(r.reader == reader && wheel_luau::same_params(&r.asked, &asked)));
        entry.relays.push(Relay { reader, address, feed, params, asked, req: None });
        let at = entry.relays.len() - 1;
        if entry.group.up {
            subscribe_relay(entry, at);
        }
        Ok(())
    })
}

/// `reader` no longer reads `asked` on `server`: wheeld stops sending it once no reader here does.
pub fn relay_release(server: &str, reader: &Reader, asked: &serde_json::Value) {
    ENTRIES.with(|e| {
        let mut entries = e.borrow_mut();
        let Some(entry) = entries.iter_mut().find(|e| e.group.key == server) else { return };
        drop_relays(entry, |r| &r.reader == reader && wheel_luau::same_params(&r.asked, asked));
    });
}

/// The client of `home` in window `window` is gone: every server stops sending what it read.
pub fn relay_release_all(window: &str, home: &str) {
    CLIENTS.with(|c| c.borrow_mut().remove(&(window.to_owned(), home.to_owned())));
    ENTRIES.with(|e| {
        for entry in e.borrow_mut().iter_mut() {
            drop_relays(entry, |r| r.reader.window == window && r.reader.home == home);
        }
    });
}

/// Remove the relays `gone` picks, and stop wheeld's forward of each feed no relay left reads.
fn drop_relays(entry: &mut Entry, gone: impl Fn(&Relay) -> bool) {
    let (dropped, kept): (Vec<Relay>, Vec<Relay>) = std::mem::take(&mut entry.relays).into_iter().partition(|r| gone(r));
    entry.relays = kept;
    for d in &dropped {
        let shared = entry.relays.iter().any(|r| r.address == d.address && r.feed == d.feed && wheel_luau::same_params(&r.params, &d.params));
        if !shared && entry.group.up {
            send(entry, &ClientMsg::FeedUnsubscribe { req: None, pane: d.address.clone(), feed: d.feed.clone(), params: d.params.clone() });
        }
    }
}

/// Invoke `action` with `args` on server `server` for `reader`, as plugin address `address`.
pub fn relay_action(server: &str, reader: Reader, address: String, action: String, args: serde_json::Value) -> Result<(), String> {
    ENTRIES.with(|e| {
        let mut entries = e.borrow_mut();
        let entry = entries.iter_mut().find(|e| e.group.key == server).ok_or_else(|| format!("this app is not connected to a server {server}"))?;
        if !entry.group.up {
            return Err(format!("{} is not connected now", entry.group.name));
        }
        let req = entry.next_req;
        entry.next_req += 1;
        entry.relay_actions.push((req, reader));
        send(entry, &ClientMsg::PluginAction { req: Some(req), pane: address, action, args });
        Ok(())
    })
}

/// The endpoint of server `server`, for a file a page draws from it.
/// `wheel.show`: show pane `pane` of server `server` (its key) in window `window`, as a click on a
/// mention of it does. Err when the app is not connected to that server or it lists no such pane.
pub fn show_pane_of(window: &str, server: &str, pane: &str) -> Result<(), String> {
    let id = ENTRIES.with(|e| {
        let entries = e.borrow();
        let entry = entries.iter().find(|e| e.group.key == server).ok_or_else(|| format!("this app is not connected to a server {server}"))?;
        if !entry.group.up {
            return Err(format!("{} is not connected now", entry.group.name));
        }
        if !entry.spaces.iter().any(|s| s.all().any(|l| l.id == pane)) {
            return Err(format!("{} has no pane {pane}", entry.group.name));
        }
        Ok(entry.group.id.clone())
    })?;
    ask(Ask::ShowPane { window: window.to_owned(), server_id: id, pane: pane.to_owned() });
    Ok(())
}

pub fn endpoint_of(server: &str) -> Option<Endpoint> {
    ENTRIES.with(|e| e.borrow().iter().find(|e| e.group.key == server).map(|e| e.endpoint.clone()))
}

fn send(entry: &Entry, message: &ClientMsg) {
    let _ = entry.out.send(daemon::frame(message));
}

fn subscribe_relay(entry: &mut Entry, at: usize) {
    let req = entry.next_req;
    entry.next_req += 1;
    let r = &mut entry.relays[at];
    r.req = Some(req);
    let message = ClientMsg::FeedSubscribe { req: Some(req), pane: r.address.clone(), feed: r.feed.clone(), params: r.params.clone() };
    send(entry, &message);
}

/// The link went down: no subscribe or action in flight is answered. The relays stay, and read
/// again when it comes up.
fn lose_relays(entry: &mut Entry, handed: &mut Vec<(Reader, Handed)>) {
    for r in &mut entry.relays {
        r.req = None;
    }
    let name = entry.group.name.clone();
    // A restarting server is no failure to show: the script gets an empty message.
    let lost = if entry.group.restart.blocks() { String::new() } else { format!("lost the connection to {name}") };
    for (_, reader) in entry.relay_actions.drain(..) {
        handed.push((reader, Handed::Action(Err(lost.clone()))));
    }
}

/// A frame from the server for the relays: a feed's value or change, an action's result, or a
/// refusal of either.
fn relay_message(entry: &mut Entry, message: &ServerMsg, handed: &mut Vec<(Reader, Handed)>) {
    match message {
        ServerMsg::FeedUpdate { pane, feed, params, value, patch, stale, .. } => {
            for r in entry.relays.iter().filter(|r| &r.address == pane && &r.feed == feed && wheel_luau::same_params(&r.params, params)) {
                handed.push((r.reader.clone(), Handed::Feed { asked: r.asked.clone(), value: value.clone(), patch: patch.clone(), stale: *stale }));
            }
        }
        ServerMsg::PluginAction { req, result, .. } => {
            if let Some(at) = entry.relay_actions.iter().position(|(r, _)| r == req) {
                let (_, reader) = entry.relay_actions.remove(at);
                handed.push((reader, Handed::Action(Ok(result.clone()))));
            }
        }
        ServerMsg::Error { req: Some(req), message, .. } => {
            if let Some(at) = entry.relay_actions.iter().position(|(r, _)| r == req) {
                let (_, reader) = entry.relay_actions.remove(at);
                handed.push((reader, Handed::Action(Err(message.clone()))));
            }
            // wheeld keeps one forward per feed, whose errors carry the latest reader's req: every
            // reader of that feed hears it. A failed feed is not held, so the pane's next read asks again.
            if let Some(hit) = entry.relays.iter().find(|r| r.req == Some(*req)).map(|r| (r.address.clone(), r.feed.clone(), r.params.clone())) {
                let failed: Vec<Relay> = std::mem::take(&mut entry.relays).into_iter().filter_map(|r| {
                    let same = r.address == hit.0 && r.feed == hit.1 && wheel_luau::same_params(&r.params, &hit.2);
                    if same { handed.push((r.reader.clone(), Handed::FeedFailed { asked: r.asked.clone(), message: message.clone() })); None } else { Some(r) }
                }).collect();
                entry.relays = failed;
            }
        }
        _ => {}
    }
}

/// Give `reader` what server `server` sent it. A reader whose window or client is gone has its
/// relays dropped.
fn hand(cx: &mut App, server: &str, reader: Reader, what: Handed) {
    let client = CLIENTS.with(|c| c.borrow().get(&(reader.window.clone(), reader.home.clone())).and_then(gpui::WeakEntity::upgrade));
    let Some(client) = client else {
        ENTRIES.with(|e| {
            if let Some(entry) = e.borrow_mut().iter_mut().find(|e| e.group.key == server) {
                drop_relays(entry, |r| r.reader == reader);
            }
        });
        return;
    };
    client.update(cx, |c, cx| {
        match what {
            Handed::Feed { asked, value, patch, stale } => c.on_remote_feed(&reader.pane, &asked, value.as_ref(), patch.as_ref(), stale),
            Handed::FeedFailed { asked, message } => c.on_remote_feed_failed(&reader.pane, &asked, &message),
            Handed::Action(result) => c.on_remote_action(&reader.pane, result),
        }
        cx.notify();
    });
}

/// Each session's tabs, in its order.
fn tabs(sessions: &[layout::Session], spaces: &[layout::Space]) -> Vec<(String, Vec<Tab>)> {
    sessions.iter().map(|s| (s.id.clone(), s.spaces.iter().filter_map(|id| spaces.iter().find(|sp| &sp.id == id)).map(Tab::of).collect())).collect()
}

fn name_of(key: &str) -> String {
    ENTRIES.with(|e| e.borrow().iter().find(|e| e.group.key == key).map_or_else(|| key.to_owned(), |e| e.group.name.clone()))
}

fn run(cx: &mut App, ask: Ask) {
    match ask {
        Ask::Switch { window, server, session } => switch(cx, &window, &server, &session),
        Ask::Show { window, server, session, space } => {
            switch(cx, &window, &server, &session);
            // The space goes to that wheeld's client, which a first visit has not shown yet.
            if let Some(client) = crate::window_handle(&window).and_then(|handle| handle.loaded(cx, &server)) {
                client.update(cx, |client, cx| {
                    client.show_when_listed(space);
                    cx.notify();
                });
            }
        }
        Ask::ShowPane { window, server_id, pane } => show_pane(cx, &window, &server_id, &pane),
        Ask::NewSession { window, server } => new_session(cx, window, server),
        Ask::Reorder { server, session, index } => reorder(server, session, index),
        Ask::Pair { window, attempt, code, address } => {
            let task = pair(cx, code, servers::device_name(), address);
            added(cx, window, attempt, task);
        }
        Ask::Add { window, attempt, url } => {
            let task = add_host(cx, url, servers::device_name());
            added(cx, window, attempt, task);
        }
        Ask::Remove { server } => match servers::remove(&servers::default_file(), &server) {
            Ok(()) => {
                log(format!("server {server}: removed"));
                sync(cx);
            }
            Err(e) => log(format!("server {server}: not removed: {e:#}")),
        },
        Ask::SetEnabled { server, enabled } => {
            let file = servers::default_file();
            let result = servers::read(&file).and_then(|mut list| {
                let host = list.iter_mut().find(|s| s.id == server).ok_or_else(|| anyhow!("no server {server} in {}", file.display()))?;
                host.enabled = enabled;
                servers::save(&file, &list)
            });
            match result {
                Ok(()) => log(format!("server {server}: {}", if enabled { "turned on" } else { "turned off" })),
                Err(e) => log(format!("server {server}: not changed: {e:#}")),
            }
        }
        Ask::Reconnect { server } => {
            if server != crate::daemon::LOCAL {
                ENTRIES.with(|e| e.borrow_mut().retain(|e| e.group.key != server));
                crate::close_connection(&server, "reconnecting");
                log(format!("server {server}: reconnecting"));
                sync(cx);
            }
        }
        Ask::Redial { window, server } => {
            ENTRIES.with(|e| {
                if let Some(entry) = e.borrow_mut().iter_mut().find(|e| e.group.key == server && !e.group.up) {
                    log(format!("server {server}: retry asked by window {window}"));
                    // Back to the arc until this try ends.
                    entry.group.failed = false;
                    entry.group.restart.clear();
                    entry.redialled_by = Some(window);
                    entry.out.retry();
                }
            });
            crate::refresh_windows(cx);
        }
        Ask::Update { window, server } => update(cx, window, server),
        Ask::Restarting => restart_step(cx, daemon::LOCAL.to_owned(), |group| group.restart.begin(now_ms(), group.up, false)),
        Ask::Resumed { server } => restart_step(cx, server, |group| group.restart.resumed(now_ms())),
        Ask::RestartFailed => restart_step(cx, daemon::LOCAL.to_owned(), |group| group.restart.fail()),
        Ask::Retry { window, server } => retry(cx, window, server),
        Ask::ForgetRestart { server } => restart_step(cx, server, |group| group.restart.clear()),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Move `server`'s restart and draw it.
fn restart_step(cx: &mut App, server: String, step: impl FnOnce(&mut Group)) {
    let changed = ENTRIES.with(|e| {
        let mut entries = e.borrow_mut();
        let Some(entry) = entries.iter_mut().find(|e| e.group.key == server) else { return false };
        let before = entry.group.restart;
        step(&mut entry.group);
        forget_asker(&mut entry.group);
        if entry.group.restart != before {
            log(format!("server {server}: restart {:?} {:?}", entry.group.restart.phase(), entry.group.restart.step()));
        }
        entry.group.restart != before
    });
    if changed {
        crate::refresh_windows(cx);
        settle(cx, server);
    }
}

/// A restart that is over is no window's to show any more.
fn forget_asker(group: &mut Group) {
    if !group.restart.shown() {
        group.asked = None;
    }
}

/// Come back to `server`'s restart when its next deadline passes.
fn settle(cx: &mut App, server: String) {
    let due = ENTRIES.with(|e| e.borrow().iter().find(|e| e.group.key == server).and_then(|e| e.group.restart.next_due()));
    let Some(due) = due else { return };
    let wait = Duration::from_millis(due.saturating_sub(now_ms()));
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        cx.update(|cx| {
            restart_step(cx, server, |group| {
                group.restart.tick(now_ms());
            })
        });
    })
    .detach();
}

/// Restart Server on a remote `server` for `window`: it runs the version its deploy staged.
fn update(cx: &mut App, window: String, server: String) {
    let sent = ENTRIES.with(|e| {
        let mut entries = e.borrow_mut();
        let entry = entries.iter_mut().find(|e| e.group.key == server && e.group.up && e.group.update.is_some())?;
        let req = entry.next_req;
        entry.next_req += 1;
        entry.out.send(daemon::frame(&ClientMsg::ServerUpdate { req: Some(req) })).ok()?;
        entry.updating.push((req, window.clone()));
        entry.updating_from = (entry.group.update == Some(true)).then(|| entry.group.source.clone());
        entry.group.restart.begin(now_ms(), true, true);
        entry.group.asked = Some(window.clone());
        Some(req)
    });
    match sent {
        Some(req) => {
            log(format!("server {server}: asked to run its staged version (req {req}) for window {window}"));
            settle(cx, server);
        }
        None => log(format!("window {window}: Restart Server on {server} not sent: the server is not up or does not stage versions")),
    }
    crate::refresh_windows(cx);
}

/// A server that answers and stages versions runs its staged one again; one that does not answer
/// is dialled again, its restart starting over.
fn retry(cx: &mut App, window: String, server: String) {
    let found = ENTRIES.with(|e| e.borrow().iter().find(|e| e.group.key == server).map(|e| (e.group.up, e.group.up && e.group.update.is_some(), e.group.restart)));
    let Some((up, stages, mut restart)) = found else { return };
    if stages {
        return update(cx, window, server);
    }
    restart.begin(now_ms(), up, false);
    ENTRIES.with(|e| e.borrow_mut().retain(|e| e.group.key != server));
    crate::close_connection(&server, "reconnecting");
    log(format!("server {server}: retrying its restart by dialling again"));
    sync(cx);
    restart_step(cx, server, |group| (group.restart, group.asked) = (restart, Some(window)));
}

/// Tell `window` how its add `attempt` went once `task` ends.
fn added(cx: &mut App, window: String, attempt: u64, task: Task<Result<servers::Server>>) {
    cx.spawn(async move |cx| {
        let result = task.await.map(|s| s.label).map_err(|e| format!("{e:#}"));
        cx.update(|cx| {
            if let Some(handle) = crate::window_handle(&window) {
                let _ = handle.update(cx, |client, _, cx| {
                    client.paired(attempt, result);
                    cx.notify();
                });
            }
        });
    })
    .detach();
}

/// Show `session` of `server` in `window`: the window's own server selects it, another server's
/// moves the window's connection there first.
fn switch(cx: &mut App, window: &str, server: &str, session: &str) {
    let Some(handle) = crate::window_handle(window) else {
        log(format!("window {window} closed before session {session} of server {server} could show"));
        return;
    };
    let own = handle.read(cx).map(|c| c.server() == server).unwrap_or(false);
    if own {
        let _ = handle.update(cx, |client, _, cx| {
            client.select_session(session);
            cx.notify();
        });
        return;
    }
    let Some(endpoint) = ENTRIES.with(|e| e.borrow().iter().find(|e| e.group.key == server).map(|e| e.endpoint.clone())) else {
        log(format!("window {window}: no server {server} to switch to"));
        return;
    };
    crate::switch_server(cx, handle, endpoint, session.to_owned());
}

/// Show `pane` of the server with id `server_id` in `window`, moving the window's connection there first.
fn show_pane(cx: &mut App, window: &str, server_id: &str, pane: &str) {
    let found = ENTRIES.with(|e| {
        e.borrow().iter().find(|e| e.group.id == server_id).and_then(|e| {
            let space = e.spaces.iter().find(|s| s.all().any(|l| l.id == pane))?.id.clone();
            let session = crate::windows::session_holding(&e.layout_sessions, &space)?.id.clone();
            Some((e.group.key.clone(), session, space))
        })
    });
    let Some((server, session, space)) = found else {
        log(format!("window {window}: pane {pane} of server {server_id} is gone"));
        return;
    };
    switch(cx, window, &server, &session);
    if let Some(client) = crate::window_handle(window).and_then(|handle| handle.loaded(cx, &server)) {
        client.update(cx, |client, cx| {
            client.show_pane_when_listed(space, pane.to_owned());
            cx.notify();
        });
    }
}

/// Send `server` the move of one of its sessions.
fn reorder(server: String, session: String, index: usize) {
    let sent = ENTRIES.with(|e| {
        let mut entries = e.borrow_mut();
        let entry = entries.iter_mut().find(|e| e.group.key == server && e.group.up)?;
        let req = entry.next_req;
        entry.next_req += 1;
        entry.out.send(daemon::frame(&ClientMsg::SessionReorder { req: Some(req), session: session.clone(), index })).ok()
    });
    log(format!("server {server}: session {session} move to {index}: {}", if sent.is_some() { "sent" } else { "not sent" }));
}

/// New Session on `server` for `window`: the name is the first free one on that server.
fn new_session(cx: &mut App, window: String, server: String) {
    let sent = ENTRIES.with(|e| {
        let mut entries = e.borrow_mut();
        let entry = entries.iter_mut().find(|e| e.group.key == server)?;
        if !entry.group.up {
            return None;
        }
        let taken: Vec<&str> = entry.group.sessions.iter().map(|(_, n)| n.as_str()).collect();
        let name = header::session_name(&taken);
        let req = entry.next_req;
        entry.next_req += 1;
        entry.out.send(daemon::frame(&ClientMsg::SessionNew { req: Some(req), name: name.clone(), dir: Some("~".into()) })).ok()?;
        entry.pending.push((req, window.clone()));
        Some((req, name))
    });
    let Some((req, name)) = sent else {
        log(format!("window {window}: New Session on {server} not sent: the server is not up"));
        return;
    };
    log(format!("server {server}: asked for session {name} (req {req}) for window {window}"));
    cx.spawn(async move |cx| {
        cx.background_executor().timer(NEW_SESSION_WAIT).await;
        let dropped = ENTRIES.with(|e| {
            let mut entries = e.borrow_mut();
            let entry = entries.iter_mut().find(|e| e.group.key == server)?;
            let i = entry.pending.iter().position(|(r, _)| *r == req)?;
            Some(entry.pending.remove(i).1)
        });
        if let Some(window) = dropped {
            log(format!("server {server}: no answer to New Session (req {req}) for window {window} in {}s", NEW_SESSION_WAIT.as_secs()));
            cx.update(|cx| tell(cx, &window, &server, format!("{} did not answer New Session", name_of(&server))));
        }
    })
    .detach();
}

/// Pair with the server `code` names as `device` and list it. A server listed already keeps its
/// connection. The code is never logged.
pub fn pair(cx: &mut App, code: String, device: String, address: Option<String>) -> Task<Result<servers::Server>> {
    let job = cx.background_executor().spawn(async move { servers::pair(&servers::default_file(), &code, &device, address.as_deref()) });
    listed(cx, job, "paired with")
}

/// Add the host at `url`, an ssh:// login or a tailnet address, as `device`, and list it.
pub fn add_host(cx: &mut App, url: String, device: String) -> Task<Result<servers::Server>> {
    let job = cx.background_executor().spawn(async move { servers::add(&servers::default_file(), &url, &device) });
    listed(cx, job, "added")
}

/// Once `job` has saved a host, list it beside the others; a host listed already keeps its
/// connection.
fn listed(cx: &mut App, job: Task<Result<servers::Server>>, verb: &'static str) -> Task<Result<servers::Server>> {
    cx.spawn(async move |cx| {
        let server = job.await.inspect_err(|e| log(format!("adding a host failed: {e:#}")))?;
        log(format!("{verb} server {} ({})", server.id, server.label));
        let endpoint = servers::endpoint(&server, None).map_err(|e| anyhow!("{verb} {}, but its address is unusable: {e:#}", server.label))?;
        let name = server.label.clone();
        cx.update(|cx| add(cx, endpoint, name));
        Ok(server)
    })
}

/// An error a window should see as a notice.
fn tell(cx: &mut App, window: &str, server: &str, text: String) {
    if let Some(handle) = crate::window_handle(window) {
        let _ = handle.update(cx, |client, _, cx| {
            client.directory_error(server, text);
            cx.notify();
        });
    }
}


/// A server with `spaces`, listed as up, for a check that has no connection to dial.
#[cfg(test)]
pub fn seed(group: Group, endpoint: Endpoint, spaces: Vec<layout::Space>) {
    let (out, _) = Outbox::detached();
    ENTRIES.with(|e| e.borrow_mut().push(Entry { group, endpoint, out, spaces, layout_sessions: vec![], pending: vec![], updating: vec![], updating_from: None, redialled_by: None, next_req: 100, reported: String::new(), feeds_offered: false, relays: vec![], relay_actions: vec![], _pump: Task::ready(()) }));
}

#[cfg(test)]
pub fn clear() {
    ENTRIES.with(|e| e.borrow_mut().clear());
}

#[cfg(test)]
mod relay_tests {
    use super::*;
    use serde_json::json;

    /// Server `b`, up, whose frames land in the receiver.
    fn server_b() -> std::sync::mpsc::Receiver<String> {
        clear();
        let (out, sent) = Outbox::detached();
        let group = Group { key: "b".into(), id: "b".into(), name: "mac".into(), color: None, platform: String::new(), icon: String::new(), up: true, restart: Default::default(), asked: None, update: None, failed: false, unpaired: false, behind: None, source: String::new(), sessions: vec![], tabs: vec![] };
        let endpoint = Endpoint::remote("wss://b/ws", "b", "t", "");
        ENTRIES.with(|e| e.borrow_mut().push(Entry { group, endpoint, out, spaces: vec![], layout_sessions: vec![], pending: vec![], updating: vec![], updating_from: None, redialled_by: None, next_req: 100, reported: String::new(), feeds_offered: false, relays: vec![], relay_actions: vec![], _pump: Task::ready(()) }));
        sent
    }

    fn reader(pane: &str) -> Reader {
        Reader { window: "w1".into(), home: "local".into(), pane: pane.into() }
    }

    fn frames(sent: &std::sync::mpsc::Receiver<String>) -> Vec<serde_json::Value> {
        std::thread::sleep(Duration::from_millis(50));
        sent.try_iter().map(|t| serde_json::from_str(&t).unwrap()).collect()
    }

    fn message(entry_msg: serde_json::Value) -> Vec<(Reader, Handed)> {
        let msg: ServerMsg = serde_json::from_value(entry_msg).unwrap();
        let mut handed = vec![];
        ENTRIES.with(|e| relay_message(e.borrow_mut().iter_mut().find(|e| e.group.key == "b").unwrap(), &msg, &mut handed));
        handed
    }

    #[gpui::test]
    fn a_restart_no_window_shows_ends_on_the_layout_and_tells_a_rollback(cx: &mut gpui::TestAppContext) {
        let _sent = server_b();
        cx.update(|cx| {
            ENTRIES.with(|e| {
                let group = &mut e.borrow_mut()[0].group;
                (group.source, group.update) = ("old".into(), Some(true));
            });
            update(cx, "w1".into(), "b".into());
            on_event(cx, "b", Event::Down("gone".into()));
            on_event(cx, "b", Event::Up(Box::new(Endpoint::remote("wss://b/ws", "b", "t", ""))));
            let spaces = serde_json::from_value(json!({"ev": "spaces", "spaces": [], "sessions": []})).unwrap();
            on_event(cx, "b", Event::Message(Box::new(spaces)));
            assert_eq!(groups()[0].restart.phase(), crate::restart::Phase::Back);
            // The rollback points `staged` back at the old version, so only the source tells.
            let status = serde_json::from_value(json!({"ev": "status", "version": "", "uptime_secs": 0, "log_path": "", "terms": [], "perms": [], "spaces": [], "host": {"exe": "", "folders": [], "id": "b", "name": "mac", "source": "old", "staged": "old"}})).unwrap();
            on_event(cx, "b", Event::Message(Box::new(status)));
            assert!(groups()[0].restart.kept_old());
        });
    }

    #[gpui::test]
    fn a_paired_server_keeps_its_listed_id_whatever_its_status_reports(cx: &mut gpui::TestAppContext) {
        let _sent = server_b();
        cx.update(|cx| {
            let status = serde_json::from_value(json!({"ev": "status", "version": "", "uptime_secs": 0, "log_path": "", "terms": [], "perms": [], "spaces": [], "host": {"exe": "", "folders": [], "id": "another", "name": "mac"}})).unwrap();
            on_event(cx, "b", Event::Message(Box::new(status)));
            assert_eq!(groups()[0].id, "b");
        });
    }

    #[gpui::test]
    fn a_server_no_window_shows_still_has_the_app_s_offers(cx: &mut gpui::TestAppContext) {
        let sent = server_b();
        cx.update(|cx| {
            on_event(cx, "b", Event::Up(Box::new(Endpoint::remote("wss://b/ws", "b", "t", ""))));
            let ops: Vec<_> = frames(&sent).iter().map(|f| f["op"].clone()).collect();
            assert_eq!(ops, ["render_offer", "window_offer"]);
            on_event(cx, "b", Event::Message(Box::new(ServerMsg::RenderPane { id: 7, pane: "p1".into(), full: false })));
            let out = frames(&sent);
            assert_eq!((out[0]["op"].as_str(), out[0]["id"].as_u64()), (Some("render_refused"), Some(7)), "{out:?}");
        });
    }

    #[test]
    fn showing_a_pane_needs_a_server_the_app_holds_that_lists_it() {
        server_b();
        assert_eq!(show_pane_of("w1", "c", "p9"), Err("this app is not connected to a server c".to_owned()));
        assert_eq!(show_pane_of("w1", "b", "p9"), Err("mac has no pane p9".to_owned()));
        ENTRIES.with(|e| e.borrow_mut()[0].group.up = false);
        assert_eq!(show_pane_of("w1", "b", "p9"), Err("mac is not connected now".to_owned()));
    }

    #[test]
    fn two_panes_share_a_remote_read_each_hears_it_and_the_last_to_leave_ends_it() {
        let sent = server_b();
        let asked = json!({"server": "b", "feed": "feed.posts", "params": {"scope": "server"}});
        for pane in ["p1", "p2"] {
            relay_subscribe("b", reader(pane), "plugin:feed/feed".into(), "feed.posts".into(), json!({"scope": "server"}), asked.clone()).unwrap();
        }
        let out = frames(&sent);
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(out.iter().all(|f| f["op"] == "feed_subscribe" && f["pane"] == "plugin:feed/feed" && f["feed"] == "feed.posts"), "{out:?}");

        // An update reaches both readers, with the params each gave `wheel.remote`.
        let handed = message(json!({"ev": "feed_update", "req": 101, "pane": "plugin:feed/feed", "feed": "feed.posts", "params": {"scope": "server"}, "value": {"posts": []}}));
        let panes: Vec<&str> = handed.iter().map(|(r, h)| { assert!(matches!(h, Handed::Feed { asked: a, value: Some(_), .. } if *a == asked)); r.pane.as_str() }).collect();
        assert_eq!(panes, ["p1", "p2"]);

        // The first to leave sends nothing; the last ends the server's forward.
        relay_release("b", &reader("p1"), &asked);
        assert!(frames(&sent).is_empty());
        relay_release("b", &reader("p2"), &asked);
        let out = frames(&sent);
        assert_eq!((out.len(), out[0]["op"].as_str()), (1, Some("feed_unsubscribe")), "{out:?}");
    }

    #[test]
    fn a_refusal_reaches_every_reader_of_that_feed_and_a_closed_window_ends_its_reads() {
        let sent = server_b();
        let asked = json!({"server": "b", "feed": "feed.posts", "params": {}});
        for pane in ["p1", "p2"] {
            relay_subscribe("b", reader(pane), "plugin:feed/feed".into(), "feed.posts".into(), json!({}), asked.clone()).unwrap();
        }
        frames(&sent);
        // wheeld answers with the latest reader's req.
        let handed = message(json!({"ev": "error", "req": 101, "message": "plugin:feed/feed (feed.feed) may not read feed.posts"}));
        assert_eq!(handed.iter().filter(|(_, h)| matches!(h, Handed::FeedFailed { .. })).count(), 2);
        assert!(ENTRIES.with(|e| e.borrow()[0].relays.is_empty()), "a failed read is not held");

        // A window that closes ends what its panes read.
        relay_subscribe("b", reader("p1"), "plugin:feed/feed".into(), "feed.posts".into(), json!({}), asked.clone()).unwrap();
        frames(&sent);
        relay_release_all("w1", "local");
        let out = frames(&sent);
        assert_eq!((out.len(), out[0]["op"].as_str()), (1, Some("feed_unsubscribe")), "{out:?}");
        // A server the app is not connected to is refused.
        assert!(relay_subscribe("c", reader("p1"), "plugin:feed/feed".into(), "feed.posts".into(), json!({}), asked).is_err());
    }
}
