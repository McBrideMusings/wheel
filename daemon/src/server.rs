use crate::spaces::SpaceDir;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::JoinHandle;
use wheel_proto::{AgentPermissions, ClientMsg, ContextUse, PlanItem, ServerMsg};

use crate::perms::Perms;
use crate::pty::Term;
use crate::render::Side;
use crate::resume::Harness;
use crate::agent::{SwitchTo, Restart, Agent, AgentAttachment, AgentConfig};
use crate::shell::{Control, Launch, Seat};
use crate::spaces::{Spaces, StartOptions};

/// What an agent starts from besides its name, pane, agent and directory.
#[derive(Default)]
pub(crate) struct AgentStart {
    /// A conversation to resume.
    pub conversation: Option<String>,
    /// A conversation to copy, and through how many turns.
    pub fork: Option<(String, usize)>,
    /// The agent's configuration directory, when it is not the one `agent.<name>.home` names.
    pub home: Option<String>,
    pub context: Option<ContextUse>,
    pub steps: Vec<PlanItem>,
    pub model: Option<String>,
    pub permissions: AgentPermissions,
    /// Environment values picked for the agent (`pane_reload`'s `set`), other than its home
    /// variable, which `home` carries. Set last, so they win over Wheel's own.
    pub env: BTreeMap<String, String>,
}

/// An agent pane's choices while the pane is a terminal: the model and mode (config option id,
/// value), the permissions it was started with and the conversations it had shown.
#[derive(Clone)]
pub(crate) struct CarriedView {
    pub options: Vec<(String, String)>,
    pub permissions: AgentPermissions,
    pub visited: Vec<String>,
}

/// Unfinished agent messages by pane, as the layout file holds them.
pub(crate) type Unfinisheds = std::collections::BTreeMap<String, Vec<crate::agent::Unfinished>>;

/// Messages queued for one client. When a client stops reading, its agent forwarders block here,
/// fall behind the broadcast, and resync with a fresh transcript instead of growing memory.
const OUTBOX: usize = 256;

/// Who ends a terminal. A re-exec's handoff carries it.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Owner {
    /// A pane shows it; it ends when the pane closes or changes kind, so the pane can still
    /// replay a shell that exited.
    Pane,
    /// Opened with `term_open`; it ends with `term_close`, or once its shell has exited and a
    /// client has been sent the exit. Until then `status` lists it with `alive: false`.
    Client,
}

pub(crate) struct Held {
    pub(crate) term: Arc<Term>,
    pub(crate) owner: Owner,
}

/// The waits around an agent starting.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentTiming {
    pub restart: Restart,
    /// How long `start_pane` waits for a new agent to be ready or give up.
    pub start_wait: Duration,
}

impl Default for AgentTiming {
    fn default() -> Self {
        AgentTiming {
            restart: Restart::default(),
            start_wait: Duration::from_secs(60),
        }
    }
}

/// A connection and the columns and rows it asked a terminal to have.
type SizeRequest = (SocketAddr, u16, u16);

/// Which listener a request came in on. A token means different things on each: the local one
/// takes the token file's, the remote one only a paired device's credential (ADR-0015).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Listener {
    Local,
    /// The remote listener, by connection.
    Remote(u64),
    /// wheeld's tailnet node, by connection: a caller WhoIs admitted, holding the credential its
    /// node was given.
    Tailnet(u64),
}

/// How long a connection from another machine may take to send one whole request head, the wait
/// between two requests included. A socket a route upgraded and a response still streaming are
/// past their head, so neither is cut.
pub(crate) const HEAD_WAIT: Duration = Duration::from_secs(10);

/// Serve `app` on `listener` as `axum::serve` does, closing a connection that has not sent a whole
/// request head within [`HEAD_WAIT`], so one that says nothing does not keep its place among the
/// connections the listener allows. `peer` makes what the routes read as the connection's
/// `ConnectInfo`, and `link` names the connection as the routes' [`Listener`] does, so revoking a
/// device that authenticated on it ends it ([`crate::links`]).
pub(crate) async fn serve_heads_in_time<L, C>(
    mut listener: L,
    app: Router,
    links: crate::links::Links,
    peer: impl Fn(L::Addr) -> C,
    link: impl Fn(&C) -> Listener,
) where
    L: axum::serve::Listener,
    L::Io: crate::remote::Seated,
    C: Clone + Send + Sync + 'static,
{
    loop {
        let (io, addr) = listener.accept().await;
        let peer = peer(addr);
        let io = links.hold(link(&peer), io);
        let routes = app.clone().layer(axum::Extension(axum::extract::ConnectInfo(peer)));
        tokio::spawn(async move {
            // hyper's own HTTP/1 server: hyper-util's protocol detection waits for a connection's
            // first bytes with no limit, before any head timer runs.
            let mut http = hyper::server::conn::http1::Builder::new();
            http.timer(hyper_util::rt::TokioTimer::new()).header_read_timeout(HEAD_WAIT);
            let service = hyper_util::service::TowerToHyperService::new(routes);
            if let Err(e) = http.serve_connection(hyper_util::rt::TokioIo::new(io), service).with_upgrades().await {
                tracing::debug!(error = %e, "a connection ended with an error");
            }
        });
    }
}

/// The listener a request came in on, which every listener's router sets.
pub(crate) fn listener_of(parts: &axum::http::request::Parts) -> Result<Listener, StatusCode> {
    parts.extensions.get::<Listener>().copied().ok_or(StatusCode::INTERNAL_SERVER_ERROR)
}

/// The caller of a request, let in from its head alone (no `Origin`, and the bearer token): an
/// extractor ahead of the body's runs first, so a refused request's body is never read.
pub(crate) struct Admitted(pub(crate) Caller);

impl axum::extract::FromRequestParts<Arc<AppState>> for Admitted {
    type Rejection = StatusCode;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, StatusCode> {
        let listener = listener_of(parts)?;
        let via = parts.uri.path().trim_start_matches('/').split('/').next().unwrap_or_default();
        state.admit(via, &parts.headers, crate::uploads::bearer(&parts.headers), listener).map(Admitted)
    }
}

/// Who a request was admitted as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Caller {
    /// A client holding the token file.
    Local,
    /// A process wheeld started, holding its narrower token (ADR-0084).
    Child(crate::tokens::Child),
    /// A paired device, by id.
    Device(String),
}

/// What a terminal's agent last said it is doing, and for `needs_you`, what it waits on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Report {
    pub status: wheel_proto::ReportedStatus,
    pub reason: Option<String>,
}

/// The longest [`AppState::start_kept_agents`] waits between asks of a login shell that gave
/// no answer for a kept agent's home.
const KEPT_AGENT_RETRY_MOST: Duration = Duration::from_secs(300);

/// A connection watching a space's processes: the space and where its updates go.
type ProcsWatcher = (String, mpsc::WeakSender<ServerMsg>);

pub struct AppState {
    /// The toast button commands running now, by command, folder and pane.
    pub(crate) toast_running: crate::page_run::ToastRunning,
    started: Instant,
    /// This wheeld's id (`identity::load_or_create`); empty only when the support directory
    /// cannot be written, which `main` refuses to run with.
    pub(crate) server_id: String,
    /// The paired devices and the pairing tokens waiting to be used.
    pub(crate) devices: crate::devices::Devices,
    /// The signing token for Apple's push service.
    pub(crate) push: crate::push::Push,
    /// The tailnet node (`server.tailnet.enabled`).
    pub(crate) tailnet: crate::tailnet::Tailnet,
    /// Wakes the Live Activity follower when a phone registers a token.
    pub(crate) activity: crate::activity::Activity,
    /// A device id whose pairing was just revoked; its connections close.
    pub(crate) revoked: broadcast::Sender<String>,
    /// The connections other machines hold, which a revoke cuts.
    pub(crate) links: crate::links::Links,
    /// Told once, when wheeld receives SIGTERM or SIGINT: every connection sends its client
    /// `stopping` and closes. See [`AppState::announce_stopping`].
    pub(crate) stopping: broadcast::Sender<()>,
    /// One token per open websocket connection; `announce_stopping` waits for them all to drop.
    connections: tokio_util::task::TaskTracker,
    /// The Mac app that owns the windows, once it has attached (ADR-0014).
    pub(crate) mac_apps: crate::mac_windows::MacApps,
    /// What each connected client's windows show, as the clients reported it (ADR-0022).
    pub(crate) views: crate::clients::Views,
    /// The remote listener, once it is bound: set by [`crate::remote::start`].
    pub(crate) remote: Mutex<Option<crate::remote::Remote>>,
    /// The remote listener's mdns announcement, while it has one.
    pub(crate) announcement: Mutex<Option<crate::announce::Announcement>>,
    pub(crate) log_path: String,
    token: String,
    pub(crate) next_id: AtomicU64,
    /// The Files panes each connection reported unsaved edits in (`panes_dirty`), by the id
    /// [`crate::fs_pane::DirtyPanes`] took; a connection's entry goes with it.
    pub(crate) dirty_panes: Mutex<HashMap<u64, HashSet<String>>>,
    /// The login shell's answers for agent home variables, per checkout.
    agent_homes: crate::agent_homes::AgentHomes,
    /// Each connection watching a space's processes (`procs_watch`), and whether the one sampler
    /// that serves them all is running.
    pub(crate) procs_watchers: Mutex<(Vec<ProcsWatcher>, bool)>,
    /// How many times the sampler scanned the process table, for the tests.
    pub(crate) procs_scans: AtomicU64,
    /// The last status built and when its build began, shared by callers that asked before then.
    status_built: tokio::sync::Mutex<Option<(std::time::Instant, ServerMsg)>>,
    /// How many statuses were built, for the log and the tests.
    pub(crate) status_builds: AtomicU64,
    pub(crate) terms: Mutex<HashMap<String, Held>>,
    /// The terminals the wheeld that re-executed into this one left running, by id, until the
    /// layout's restore takes them over (`handoff`).
    pub(crate) carried: Mutex<HashMap<String, crate::handoff::Carried>>,
    /// How many of them this wheeld took over.
    pub(crate) terms_carried: std::sync::atomic::AtomicU32,
    /// Daemon-wide events (permission requests, every agent's state, layout) every connection
    /// forwards.
    pub(crate) global: broadcast::Sender<ServerMsg>,
    /// The status follower's subscription to `global`, taken when the state is made so it sees
    /// every event from the first, those of the agents a restore starts before serving included;
    /// [`crate::status::follow`] takes it.
    pub(crate) status_events: Mutex<Option<broadcast::Receiver<ServerMsg>>>,
    pub(crate) perms: Arc<Perms>,
    /// Every running agent by name: the ones agent panes own.
    pub(crate) agents: Mutex<HashMap<String, Arc<Agent>>>,
    /// Sent each time a pane's agent joins `agents`, so an attach waiting on it streams at once.
    pub(crate) agent_added: watch::Sender<()>,
    pub(crate) agent_timing: Mutex<AgentTiming>,
    /// The connection holding each named lease: `voice` (`crate::leases`).
    pub(crate) leases: crate::leases::Leases,
    /// Each connection's voice call (`agent_voice`); cleared when the connection has no voice lease.
    pub(crate) voiced: Mutex<HashMap<SocketAddr, crate::leases::Voiced>>,
    /// Numbers `agent_voice` calls, and each connection's latest, so a voice agent still starting
    /// yields to a later call.
    pub(crate) voice_calls: std::sync::atomic::AtomicU64,
    pub(crate) voice_latest: Mutex<HashMap<SocketAddr, u64>>,
    /// One queue per event hook, so each runs its events in order (`crate::hooks`).
    pub(crate) hook_runs: crate::hooks::Runs,
    /// A pane agent's failed build or test command, as (agent, command), for the event hooks
    /// (`crate::agent::build_command`).
    pub(crate) build_failures: broadcast::Sender<(String, String)>,
    /// Every agent event the hooks are told about, as the JSON a hook reads, for the
    /// `agent_events_follow` streams (`crate::hooks`).
    pub(crate) agent_events: broadcast::Sender<Arc<serde_json::Value>>,
    /// Panes whose `start_agent` is still running, so a second agent start on one of them is
    /// refused instead of replacing the agent that is coming up. Other kind changes are not held.
    pub(crate) agent_starts: Mutex<HashSet<String>>,
    /// What an agent pane had when it became a terminal, by pane, so the agent view the switch
    /// back starts takes it again. Kept in memory only.
    pub(crate) view_options: Mutex<HashMap<String, CarriedView>>,
    pub(crate) spaces: Mutex<Spaces>,
    /// Top-level keys of the saved file this build does not know, written back on every save.
    pub(crate) saved_extra: Mutex<serde_json::Map<String, serde_json::Value>>,
    /// Directories spaces were made for, newest first, one row per directory, at most
    /// [`crate::spaces::RECENT_LIMIT`]. Saved beside the layout.
    pub(crate) recent: Mutex<Vec<wheel_proto::RecentDir>>,
    /// Where the layout is saved; None keeps it in memory only.
    pub(crate) state_file: Mutex<Option<PathBuf>>,
    /// This instance's own directory, holding its token and saved layout.
    pub(crate) instance_dir: PathBuf,
    /// Plugin storage (`crate::store`), or why its file could not be opened.
    pub(crate) store: Result<Arc<crate::store::Queue>, String>,
    /// The plugin packages in folders the last census found, by id: each id's package folders
    /// (`crate::store_feed`), so a plugin whose folders go is known as removed.
    pub(crate) plugin_census: Mutex<std::collections::BTreeMap<String, std::collections::BTreeSet<String>>>,
    /// This machine's `wheel.toml`: its settings and its `machine` artifact entries. `machine`
    /// artifacts' folders live beside it, so every project on this machine can open them.
    pub(crate) machine_file: PathBuf,
    /// Which daemon this is, set once as `wheeld` starts; unset is the default instance.
    pub(crate) instance: std::sync::OnceLock<crate::settings::Instance>,
    /// Every Claude login's usage, as the usage strip shows it.
    pub(crate) usage: crate::usage::Usage,
    /// Every Codex login's usage; `usage` above holds Claude's.
    pub(crate) codex_usage: crate::usage::Usage,
    /// `wheeld` itself. [`crate::posix_spawn::TTY_HELPER`], the program beside it, is a new
    /// terminal's first step on macOS and a command's warden.
    pub(crate) wheeld: PathBuf,
    /// One writer at a time for a `wheel.toml`, whichever file: a settings write is a read, a
    /// change and a rename, and two of them interleaved would drop a key.
    pub(crate) settings_write: Mutex<()>,
    /// The watch on the `wheel.toml` files, and what clients were last told each scope resolves to.
    pub(crate) settings_watch: Mutex<Option<crate::settings_watch::Watch>>,
    pub(crate) settings_seen: Mutex<crate::settings_watch::Seen>,
    #[cfg(test)]
    pub(crate) after_resolve: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// The folders watched for plugin script saves, and the script each plugin pane last sent.
    pub(crate) plugin_watch: Mutex<Option<crate::plugins::Watch>>,
    /// Which file events wake `plugin_watch`, as of its last sync.
    pub(crate) plugin_interest: std::sync::Arc<std::sync::RwLock<crate::plugin_interest::Interest>>,
    pub(crate) plugin_seen: Mutex<crate::plugins::Seen>,
    /// The backend that last answered each plugin pane's page, by pane id.
    pub(crate) page_backends: Mutex<HashMap<String, crate::plugin_pages::Answered>>,
    /// The views each space's clients were last told (`views_changed`), and the script each view
    /// last sent, by view address (none while its first read was of a file just written).
    pub(crate) views_told: Mutex<HashMap<String, Vec<wheel_proto::ViewInfo>>>,
    pub(crate) view_seen: Mutex<HashMap<String, Option<crate::plugins::Script>>>,
    /// Fired when a pane closes or changes kind, and when a plugin folder changes: each feed
    /// forward then checks again that its pane may still read its feed.
    pub(crate) grants_changed: broadcast::Sender<()>,
    /// The plugin backends running and the feeds panes read (ADR-0041).
    pub(crate) backends: crate::backends::Backends,
    pub(crate) link_cache: crate::link_preview::LinkCache,
    /// One built-in install, update or removal at a time: each reads `installed.json`, changes
    /// files and writes it back.
    pub(crate) builtins_write: Mutex<()>,
    /// Each artifact's problems as last logged, keyed by entry file, scope, name and space
    /// directory, so a listing logs them only when they change.
    pub(crate) artifact_problems_logged: Mutex<std::collections::HashMap<String, Vec<String>>>,
    /// Whether a coalesced save of the layout is already scheduled, so a burst of browser
    /// navigations is one write rather than one each.
    pub(crate) save_pending: AtomicBool,
    /// Set by the save wheeld makes as it stops ([`Self::save_layout_now`]): the layout then,
    /// with the panes whose agent was in a turn, is what the next start restores, so the agents
    /// ending as the process goes write nothing over it.
    pub(crate) layout_final: AtomicBool,
    /// Panes whose conversation is moving between its chat and its terminal, so a second switch
    /// cannot start a second program on the same conversation.
    pub(crate) switching_views: Mutex<std::collections::HashSet<String>>,
    /// How many times the layout has been written, reported by `status`: the one thing a program
    /// can compare to tell a coalesced save from a save per change.
    pub(crate) saves: AtomicU64,
    /// The layout's number, raised under the spaces lock each time the layout is broadcast, so a
    /// connection's writer can tell which of two layouts is the newer.
    pub(crate) layout_rev: AtomicU64,
    /// Client messages handled since start, keyed `<client> <op>` (client `mac`, `local` or
    /// `device`), reported by `status`.
    pub(crate) requests: Mutex<std::collections::BTreeMap<String, u64>>,
    /// What each web pane watches — its artifact's folder and its own data directory — keyed by
    /// pane id.
    pub(crate) watchers: Mutex<HashMap<String, Vec<crate::web::Watch>>>,
    /// The state store and pushed data of each web pane whose page or CLI has used them, keyed by
    /// pane id.
    pub(crate) pages: Mutex<HashMap<String, Arc<crate::page::Page>>>,
    /// The page of each artifact card (`agent_card`), keyed by its page id: the newest
    /// `cards::CARDS_KEPT` of each running agent. A card's page is served like a web pane's.
    pub(crate) card_pages: Mutex<HashMap<String, crate::cards::CardPage>>,
    /// The page of each artifact a plugin pane embeds (`plugin_embed`), keyed by its page id: the
    /// `cards::EMBEDS_KEPT` each plugin pane used last. Served like a web pane's.
    pub(crate) embed_pages: Mutex<HashMap<String, crate::cards::EmbedPage>>,
    /// Orders the uses of embed pages, so a pane past its limit drops the one it used least lately.
    pub(crate) embed_seq: std::sync::atomic::AtomicU64,
    /// The refresh runner of each web pane whose artifact declares a command, keyed by pane id.
    pub(crate) refreshers: Mutex<crate::refresh::Refreshers>,
    /// The wheel.toml watch of each web pane showing the streams built-in, keyed by pane id.
    pub(crate) builtin_feeds: Mutex<HashMap<String, crate::builtin_feed::Feed>>,
    /// Each space's title-row buttons: the `state` output seen and the list clients were told (ADR-0037).
    pub(crate) title_buttons: Mutex<crate::title_buttons::Buttons>,
    /// Which page files each pane's page fetched (`page_files.rs`).
    pub(crate) page_links: Mutex<crate::page_files::PageLinks>,
    /// When each page was last told to reload (`page_reloads.rs`).
    pub(crate) page_reloads: Arc<crate::page_reloads::PageReloads>,
    /// What each space's `[strip] command` last printed, by space id (`strip.rs`).
    pub(crate) strips: Mutex<HashMap<String, wheel_proto::StripText>>,
    /// Whether a forced usage read is running, which `wheel.usage` carries as `reading`.
    pub(crate) usage_reading: std::sync::atomic::AtomicBool,
    /// Wakes the title-button loop: a client's view changed or a `state` run finished.
    pub(crate) title_wake: tokio::sync::Notify,
    /// The merged streams started since this daemon began, by space and group (ADR-0030).
    pub(crate) streams: crate::streams::Streams,
    /// This state, for callbacks an agent runs later and for a task that saves the layout after
    /// the caller has let go of its lock.
    pub(crate) me: Weak<AppState>,
    /// The connections that offered to draw panes, and the draws waiting on them.
    pub(crate) renderers: crate::render::Renderers,
    /// The connections that can send a pane's feed, and the feeds being watched.
    pub(crate) feeds: crate::pane_feed::Feeds,
    /// wheeld's own drawing of panes, with no client (ADR-0076).
    pub(crate) headless: crate::headless::Headless,
    /// The token each render of a web page holds, with the one pane it opens.
    pub(crate) render_tokens: Mutex<HashMap<String, String>>,
    /// The local listener's address, for wheeld's own browser to open pages on.
    pub(crate) local_address: std::sync::OnceLock<SocketAddr>,
    pub(crate) pane_reads: crate::pane_data::PaneReads,
    /// The size each connection last asked of each terminal, oldest first. A terminal has one
    /// size: the newest request's. When that connection detaches or disconnects, the terminal
    /// returns to the next newest instead of keeping a size nobody is showing.
    pub(crate) term_sizes: Mutex<HashMap<String, Vec<SizeRequest>>>,
    /// Where the `wheel` command finds this daemon, handed to every terminal and agent process.
    /// None for a daemon nothing connects to by address (a test that drives it in process).
    pub(crate) control: Mutex<Option<Control>>,
    /// Why the shell integration is not fully in place, as `set_control` found it.
    pub(crate) shell_problem: Mutex<Option<String>>,
    /// The PATH every agent lookup, terminal, agent and refresh command is given, and where it
    /// came from. Held here rather than in the process environment, because a shell asked again
    /// after startup answers while other threads run, when changing the environment is unsound.
    pub(crate) login_path: Arc<Mutex<wheel_proto::LoginPath>>,
    /// The agent panes' agents a restore kept as saved because their agent could not start,
    /// started once the login shell's PATH arrives, or once it answers for the agent's home.
    pub(crate) kept_agents: Mutex<std::collections::HashSet<String>>,
    /// The agent panes that were in a turn when the last wheeld stopped and whose agent has not
    /// started since, each with the message it takes first once it does: that wheeld restarted,
    /// and the turn and its processes ended. Saved with the layout until it is sent.
    pub(crate) turn_ended: Mutex<std::collections::HashMap<String, String>>,
    /// The panes the layout file last written names as in a turn.
    pub(crate) saved_mid_turn: Mutex<Vec<String>>,
    /// By pane, the unfinished messages a restore read, until that pane's agent is spawned.
    pub(crate) unfinished: Mutex<std::collections::HashMap<String, Vec<crate::agent::Unfinished>>>,
    /// The unfinished messages the layout file holds.
    pub(crate) saved_unfinished: Mutex<Unfinisheds>,
    /// Held while kept agents are started ([`Self::start_kept_agents`]), and by a restore until
    /// its layout is set, so two starts never take `kept_agents` at once and none takes an agent
    /// the restore kept before its pane is in a space; it holds whether a loop asking the login
    /// shell again is scheduled.
    pub(crate) starting_kept_agents: tokio::sync::Mutex<bool>,
    /// Woken when a terminal's process ends or the layout changes, for a `pane_exit` that waits.
    pub(crate) term_ended: tokio::sync::Notify,
    /// Conversations a switch is moving an agent into now, by id and the agent's name, so two
    /// switches to one id cannot both pass the check that no other agent is in it.
    pub(crate) switching_into: Mutex<std::collections::HashMap<String, String>>,
    /// The pane and space statuses last sent, so a change is sent once.
    pub(crate) statuses: Mutex<crate::status::StatusBook>,
    /// What the agent in each terminal says it is doing, by terminal id: the last report, kept
    /// until the sampler sees the agent is no longer there.
    pub(crate) reports: Mutex<std::collections::HashMap<String, Report>>,
    /// The terminals whose agent waits on the person, as a child is held to it (ADR-0084).
    pub(crate) waiting: crate::tokens::Waiting,
    /// The context window each terminal's agent says it has, by terminal id; kept and dropped
    /// like `reports`.
    pub(crate) context_reports: Mutex<std::collections::HashMap<String, ContextUse>>,
    /// What each browser pane's page wrote to its console since its last load.
    pub(crate) console: Mutex<crate::console::ConsoleBuffers>,
    /// The conversation Claude Code says it is in, by terminal id: what its `SessionStart` hook
    /// last reported. Read by the sampler, which saves it as the pane's agent.
    pub(crate) conversation_reports: Mutex<std::collections::HashMap<String, String>>,
    /// The usage journal, the apps' log lines, and the shipper that sends them and `wheeld.log`
    /// to the log store.
    pub(crate) logship: crate::logship::Logship,
}

/// Keeps the layouts one connection is sent in order. A `status` is built over several awaits and
/// a `spaces` broadcast travels another channel, so either can reach the writer holding a layout
/// older than one already written, and the client replaces its layout with each it receives. A
/// `status` behind `current`'s layout takes that one; a `spaces` older than `written` is not
/// sent (false). `written` is the number of the newest layout sent.
fn newest_layout(msg: &mut ServerMsg, written: &mut u64, now: u64, current: impl FnOnce() -> (crate::spaces::Spaces, u64)) -> bool {
    match msg {
        ServerMsg::Status { spaces, sessions, layout_rev, .. } => {
            // `now` is the layout's number read without its lock, so a status that is current copies no layout.
            if now != *layout_rev {
                let (held, rev) = current();
                (*spaces, *sessions, *layout_rev) = (held.spaces, held.sessions, rev);
            }
            *written = (*written).max(*layout_rev);
            true
        }
        ServerMsg::Spaces { rev, .. } => {
            if *rev < *written {
                return false;
            }
            *written = *rev;
            true
        }
        _ => true,
    }
}

impl AppState {
    /// Tell every connected client that wheeld is stopping and wait until each connection has
    /// written that and closed, for at most two seconds: a client that sees the socket drop right
    /// after `stopping` knows a stop or restart is under way, not a crash.
    pub fn open_connections(&self) -> usize {
        self.connections.len()
    }

    pub async fn announce_stopping(&self) {
        let started = Instant::now();
        // Closed before the broadcast: a connection that opens in between sees `is_closed` and
        // tells its own client, so none misses `stopping`.
        self.connections.close();
        let told = self.stopping.send(()).unwrap_or(0);
        match tokio::time::timeout(Duration::from_secs(2), self.connections.wait()).await {
            Ok(()) => tracing::info!(
                clients = told,
                ms = started.elapsed().as_millis() as u64,
                "told every client wheeld is stopping"
            ),
            Err(_) => tracing::warn!(clients = told, "some clients did not take `stopping` in 2 s; stopping anyway"),
        }
    }

    /// `wheeld` is the `wheeld` binary, which [`crate::posix_spawn::TTY_HELPER`] lies beside.
    pub fn new(
        log_path: String,
        token: String,
        instance_dir: PathBuf,
        wheeld: PathBuf,
    ) -> Arc<AppState> {
        let machine_file = instance_dir.join(crate::settings::FILE);
        Self::with_machine_file(log_path, token, instance_dir, machine_file, wheeld)
    }

    /// [`AppState::new`] with this machine's `wheel.toml` at `machine_file`. `new` keeps it inside
    /// `instance_dir`, so a test or an embedder never touches the real `~/.wheel/wheel.toml`; the
    /// `wheeld` binary passes `--machine-file`, which defaults to that path.
    pub fn with_machine_file(
        log_path: String,
        token: String,
        instance_dir: PathBuf,
        machine_file: PathBuf,
        wheeld: PathBuf,
    ) -> Arc<AppState> {
        // The daemon's own directory: its machine settings are written there
        // whether or not anything else made it first.
        if let Err(e) = std::fs::create_dir_all(&instance_dir) {
            tracing::warn!(dir = %instance_dir.display(), error = %e, "cannot create the instance directory");
        }
        if let Some(dir) = machine_file.parent() {
            if let Err(e) = std::fs::create_dir_all(dir) {
                tracing::warn!(dir = %dir.display(), error = %e, "cannot create the machine file's directory");
            }
            // Resolved through symlinks, as a pane's folder is held.
            crate::spaces::note_machine_folder(&std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
        }
        let (global, _) = broadcast::channel(1024);
        let status_events = Mutex::new(Some(global.subscribe()));
        let page_reloads = Arc::new(crate::page_reloads::PageReloads::load(&instance_dir, global.clone()));
        let devices = crate::devices::Devices::load(&instance_dir);
        let (revoked, _) = broadcast::channel(16);
        let (stopping, _) = broadcast::channel(1);
        let logship = crate::logship::Logship::new(&instance_dir, &log_path);
        let server_id = crate::identity::load_or_create(&instance_dir).unwrap_or_else(|e| {
            tracing::error!(dir = %instance_dir.display(), error = %e, "cannot write server-id");
            String::new()
        });
        let login_path = Arc::new(Mutex::new(wheel_proto::LoginPath {
            path: std::env::var("PATH").unwrap_or_default(),
            how: "the PATH wheeld was started with".into(),
            problem: None,
        }));
        let store = crate::store::Store::open(&instance_dir.join(crate::store::FILE))
            .and_then(crate::store::Queue::start)
            .map(Arc::new);
        if let Err(e) = &store {
            tracing::error!(error = %e, "plugin storage is unavailable");
        }
        Arc::new_cyclic(|me| AppState {
            store,
            plugin_census: Default::default(),
            dirty_panes: Default::default(),
            logship,
            started: Instant::now(),
            server_id,
            devices,
            tailnet: Default::default(),
            revoked,
            links: Default::default(),
            stopping,
            connections: Default::default(),
            push: Default::default(),
            activity: Default::default(),
            mac_apps: Default::default(),
            views: Default::default(),
            remote: Mutex::new(None),
            announcement: Mutex::new(None),
            log_path,
            token,
            next_id: AtomicU64::new(1),
            agent_homes: Default::default(),
            status_built: Default::default(),
            status_builds: AtomicU64::new(0),
            procs_watchers: Mutex::new((Vec::new(), false)),
            procs_scans: AtomicU64::new(0),
            terms: Mutex::new(HashMap::new()),
            carried: Mutex::new(HashMap::new()),
            terms_carried: std::sync::atomic::AtomicU32::new(0),
            perms: Arc::new(Perms::new(global.clone())),
            global,
            status_events,
            agents: Mutex::new(HashMap::new()),
            agent_added: watch::channel(()).0,
            agent_timing: Mutex::new(AgentTiming::default()),
            leases: Default::default(),
            voiced: Default::default(),
            voice_calls: Default::default(),
            voice_latest: Default::default(),
            hook_runs: Default::default(),
            build_failures: broadcast::channel(64).0,
            agent_events: broadcast::channel(256).0,
            agent_starts: Mutex::new(HashSet::new()),
            view_options: Mutex::new(HashMap::new()),
            spaces: Mutex::new(Spaces::default()),
            toast_running: Default::default(),
            saved_extra: Mutex::new(Default::default()),
            recent: Mutex::new(Vec::new()),
            state_file: Mutex::new(None),
            settings_write: Mutex::new(()),
            settings_watch: Mutex::new(None),
            settings_seen: Mutex::new(Default::default()),
            #[cfg(test)]
            after_resolve: Default::default(),
            plugin_watch: Mutex::new(None),
            plugin_interest: Default::default(),
            plugin_seen: Mutex::new(Default::default()),
            page_backends: Mutex::new(Default::default()),
            views_told: Mutex::new(HashMap::new()),
            view_seen: Mutex::new(HashMap::new()),
            grants_changed: broadcast::channel(16).0,
            backends: Default::default(),
            link_cache: crate::link_preview::cache(),
            builtins_write: Mutex::new(()),
            artifact_problems_logged: Mutex::default(),
            save_pending: AtomicBool::new(false),
            layout_final: AtomicBool::new(false),
            switching_views: Mutex::new(Default::default()),
            saves: AtomicU64::new(0),
            layout_rev: AtomicU64::new(0),
            requests: Mutex::default(),
            waiting: crate::tokens::Waiting::load(&instance_dir),
            instance_dir,
            machine_file,
            instance: std::sync::OnceLock::new(),
            usage: crate::usage::Usage::claude(login_path.clone()),
            codex_usage: crate::usage::Usage::codex(),
            wheeld,
            watchers: Mutex::new(HashMap::new()),
            pages: Mutex::new(HashMap::new()),
            card_pages: Mutex::new(HashMap::new()),
            embed_pages: Mutex::new(HashMap::new()),
            embed_seq: std::sync::atomic::AtomicU64::new(0),
            refreshers: Mutex::new(crate::refresh::Refreshers::new()),
            builtin_feeds: Mutex::new(HashMap::new()),
            title_buttons: Mutex::new(crate::title_buttons::Buttons::default()),
            strips: Mutex::new(HashMap::new()),
            usage_reading: std::sync::atomic::AtomicBool::new(false),
            title_wake: tokio::sync::Notify::new(),
            streams: Default::default(),
            me: me.clone(),
            renderers: Default::default(),
            feeds: Default::default(),
            headless: Default::default(),
            local_address: Default::default(),
            render_tokens: Default::default(),
            pane_reads: Default::default(),
            term_sizes: Mutex::new(HashMap::new()),
            control: Mutex::new(None),
            shell_problem: Mutex::new(None),
            login_path,
            kept_agents: Mutex::new(Default::default()),
            turn_ended: Mutex::new(Default::default()),
            saved_mid_turn: Mutex::new(Vec::new()),
            unfinished: Mutex::new(Default::default()),
            saved_unfinished: Mutex::new(Default::default()),
            starting_kept_agents: tokio::sync::Mutex::new(false),
            term_ended: tokio::sync::Notify::new(),
            switching_into: Mutex::new(Default::default()),
            statuses: Mutex::new(Default::default()),
            reports: Mutex::new(Default::default()),
            context_reports: Mutex::new(Default::default()),
            console: Mutex::new(Default::default()),
            page_links: Mutex::new(Default::default()),
            page_reloads,
            conversation_reports: Mutex::new(Default::default()),
        })
    }

    /// Use `login_path` for everything started from now on, and report it in `status`.
    pub fn set_login_path(&self, login_path: wheel_proto::LoginPath) {
        match &login_path.problem {
            None => tracing::info!(path = %login_path.path, how = %login_path.how, "PATH"),
            Some(why) => {
                tracing::warn!(path = %login_path.path, how = %login_path.how, problem = %why, "PATH")
            }
        }
        *self.login_path.lock().unwrap() = login_path;
    }

    /// The PATH a lookup or a process started now gets.
    pub(crate) fn path(&self) -> String {
        self.login_path.lock().unwrap().path.clone()
    }

    /// Ask `shell` for PATH again every [`crate::login_path::RETRY`] until it gives one or fails
    /// in a way asking again cannot fix, after a first ask ran out of time. Each answer is
    /// reported in `status`, and every client is sent a fresh status once the shell gives one,
    /// since that changes which agents are found.
    pub fn ask_login_path_again(&self, shell: String, own: String) {
        let Some(state) = self.me.upgrade() else {
            return;
        };
        tokio::spawn(async move {
            for try_ in 2.. {
                tokio::time::sleep(crate::login_path::RETRY).await;
                let (shell, own) = (shell.clone(), own.clone());
                let Ok((login_path, again)) =
                    tokio::task::spawn_blocking(move || crate::login_path::ask(&shell, &own, try_))
                        .await
                else {
                    return;
                };
                let found = login_path.problem.is_none();
                state.set_login_path(login_path);
                if found {
                    state.log_agents();
                    state.start_kept_agents().await;
                    let _ = state.global.send(state.status(None).await);
                }
                if !again {
                    return;
                }
            }
        });
    }

    /// Start the agents kept as saved ([`Self::start_unstarted_agents`]), and start them again
    /// later ([`Self::schedule_kept_agents`]) when the login shell gave no answer for a home.
    pub async fn start_kept_agents(&self) {
        let mut scheduled = self.starting_kept_agents.lock().await;
        if self.start_unstarted_agents().await > 0 {
            self.schedule_kept_agents(&mut scheduled);
        }
    }

    /// Start the agents kept as saved ([`Self::start_kept_agents`]) without waiting for it, then
    /// send every client a fresh status.
    pub(crate) fn start_kept_agents_soon(&self) {
        let me = self.me.clone();
        tokio::spawn(async move {
            let Some(state) = me.upgrade() else { return };
            state.start_kept_agents().await;
            let _ = state.global.send(state.status(None).await);
        });
    }

    /// Start the agents kept as saved again after [`crate::login_path::RETRY`], then after twice
    /// as long each time up to [`KEPT_AGENT_RETRY_MOST`], until the login shell answers for every
    /// kept agent's home or the daemon is gone, unless `scheduled` says such a loop runs. The
    /// caller holds `starting_kept_agents`, so a loop ending and a new failure never pass.
    pub(crate) fn schedule_kept_agents(&self, scheduled: &mut bool) {
        if *scheduled {
            return;
        }
        *scheduled = true;
        let me = self.me.clone();
        tokio::spawn(async move {
            let mut wait = crate::login_path::RETRY;
            loop {
                tokio::time::sleep(wait).await;
                let Some(state) = me.upgrade() else { return };
                let mut scheduled = state.starting_kept_agents.lock().await;
                let left = state.start_unstarted_agents().await;
                tracing::info!(
                    left,
                    "kept agents started again after the login shell gave no home"
                );
                *scheduled = left > 0;
                drop(scheduled);
                let _ = state.global.send(state.status(None).await);
                if left == 0 {
                    return;
                }
                wait = (wait * 2).min(KEPT_AGENT_RETRY_MOST);
            }
        });
    }

    /// Tell every terminal and agent started from here where to reach this daemon with the `wheel`
    /// command at `cli`, and write the shell integration they start with. Call before restoring a
    /// layout.
    pub fn set_control(&self, url: String, token_file: PathBuf, cli: Option<PathBuf>) {
        let cli = cli.map(|cli| cli.canonicalize().unwrap_or(cli));
        let problem = match crate::shell::install(&self.instance_dir, cli.as_deref()) {
            Err(e) => {
                tracing::warn!(dir = %self.instance_dir.display(), error = %e, "cannot write the shell integration");
                Some(format!("cannot write the shell integration: {e}"))
            }
            Ok(()) if cli.is_none() => {
                tracing::warn!(
                    "no wheel command given with --cli; terminals and agents cannot run it"
                );
                Some(
                    "no wheel command given with --cli, so terminals and agents cannot run it"
                        .to_string(),
                )
            }
            Ok(()) => None,
        };
        *self.shell_problem.lock().unwrap() = problem;
        tracing::info!(%url, token_file = %token_file.display(), cli = ?cli, "wheel control for terminals and agents");
        *self.control.lock().unwrap() = Some(Control { url, token_file, server_id: self.server_id.clone(), secret: crate::shell::Secret(self.token.clone()) });
    }

    /// How to start a terminal for `seat` (its space and pane), running `shell` or the login shell.
    fn term_launch(&self, shell: Option<String>, seat: Option<Seat>, picked: &BTreeMap<String, String>, exec: Option<&str>) -> Launch {
        let mut launch = self.shell_launch(shell, seat, picked);
        // The command is the terminal's process, run by the shell the pane would have had.
        if let Some(command) = exec {
            let shell = launch
                .program
                .clone()
                .or_else(|| std::env::var("SHELL").ok().filter(|s| !s.is_empty()))
                .unwrap_or_else(|| "/bin/sh".into());
            launch.program = Some(shell);
            launch.args = vec!["-c".into(), command.into()];
        }
        launch
    }

    fn shell_launch(&self, shell: Option<String>, seat: Option<Seat>, picked: &BTreeMap<String, String>) -> Launch {
        match self.control.lock().unwrap().as_ref() {
            Some(control) => crate::shell::launch(
                shell,
                &self.path(),
                std::env::var("SHELL").ok().as_deref(),
                std::env::var("ZDOTDIR").ok().as_deref(),
                control,
                &self.instance_dir,
                seat,
                picked,
            ),
            None => Launch {
                program: shell,
                env: picked.clone().into_iter().collect(),
                ..Default::default()
            },
        }
    }

    /// The environment for the agent in `pane` of `space`: where `wheel` reaches this daemon, and a
    /// `PATH` that finds it. Empty when this daemon has no address to give.
    pub(crate) fn agent_env(&self, pane: &str) -> Vec<(String, String)> {
        self.command_env(Some(pane))
    }

    /// The environment an agent pane's command gets, for `pane` or for none (a space's strip).
    pub(crate) fn command_env(&self, pane: Option<&str>) -> Vec<(String, String)> {
        let Some(control) = self.control.lock().unwrap().clone() else {
            return Vec::new();
        };
        let mut env = crate::shell::env(&control, &self.instance_dir, pane);
        env.push(("WHEEL_AGENT_PANE".into(), "1".into()));
        env.push((
            "PATH".into(),
            crate::shell::agent_path(&self.instance_dir, &self.path()),
        ));
        env
    }

    /// The artifacts section of the brief for a pane in `dir`,
    /// and the pane's brief file (`WHEEL_BRIEF_FILE`) written with it. A listing that cannot be
    /// read is said so in the section, not left out.
    pub(crate) fn pane_brief(&self, pane: &str, dir: &str) -> String {
        let section = match self.artifact_ls_in(dir) {
            Ok((artifacts, _)) => crate::brief::artifacts_section(&artifacts),
            Err(e) => {
                tracing::warn!(%pane, error = %e, "the brief cannot list the artifacts");
                crate::brief::unreadable_section(&e)
            }
        };
        let all = self.guidance_text(None);
        self.write_brief(
            pane,
            &crate::shell::brief_file(&self.instance_dir, Some(pane)),
            &crate::brief::file_text(&section, &crate::brief::guidance_section(&all, "", "")),
        );
        // A terminal runs whichever agent the person types, so an agent with guidance of its own
        // gets a brief of its own; one without keeps the pane's.
        for agent in crate::settings::agent_names() {
            let own = self.guidance_text(Some(agent));
            let file = crate::shell::agent_brief_file(&self.instance_dir, pane, agent);
            if own.trim().is_empty() {
                let _ = std::fs::remove_file(&file);
                continue;
            }
            let guidance = crate::brief::guidance_section(&all, agent, &own);
            self.write_brief(pane, &file, &crate::brief::file_text(&section, &guidance));
        }
        section
    }

    /// Write one brief file of pane `pane`, and say so.
    fn write_brief(&self, pane: &str, file: &std::path::Path, text: &str) {
        let written = file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(file, text));
        match written {
            Ok(()) => {
                tracing::info!(%pane, file = %file.display(), bytes = text.len(), "wrote the pane's brief")
            }
            Err(e) => {
                tracing::warn!(%pane, file = %file.display(), error = %e, "cannot write the pane's brief")
            }
        }
    }

    /// The configuration directory the person's login shell gives an agent started in `cwd`, asked
    /// from the primary checkout `cwd` belongs to: a terminal opened there holds it, set by the
    /// person's own startup files, so an agent picks the same account a terminal would. None when
    /// `agent.<name>.home` is set (it decides), when the shell leaves the variable unset, or when it
    /// is the daemon's own. Err when the shell gave no answer, since the agent would otherwise
    /// start in whichever account the default is.
    pub(crate) async fn shell_agent_home(
        &self,
        agent: &str,
        cwd: &str,
    ) -> Result<Option<String>, String> {
        if self.agent_home(agent).is_some() {
            return Ok(None);
        }
        let Some(harness) = Harness::parse(agent) else {
            return Ok(None);
        };
        let asked = crate::checkout::primary(Path::new(cwd));
        let var = harness.home_var();
        let shell = crate::login_path::shell();
        let (answer, fresh) = self
            .agent_homes
            .value(&shell, &asked, var)
            .await
            .map_err(|f| format!("{shell} gave no {var} for {}: {}", asked.display(), f.why))?;
        tracing::info!(%agent, %var, asked = %asked.display(), home = %answer, shell_ran = fresh, "agent home from the login shell");
        let home = (!answer.is_empty()).then(|| PathBuf::from(answer));
        Ok(home
            .filter(|h| Some(h) != harness.daemon_home().as_ref())
            .map(|h| h.display().to_string()))
    }

    /// Start `shell`, else the login shell, on a new PTY and keep it until its owner ends it.
    /// `seat` is the pane the terminal belongs to and the directory of the space holding it, and
    /// `picked` the environment values picked for the pane's shell. A request for a new terminal:
    /// one whose process has already crashed is refused with the reason and not kept.
    pub(crate) async fn open_term(
        &self,
        cwd: String,
        shell: Option<String>,
        (cols, rows): (u16, u16),
        owner: Owner,
        seat: Option<(Seat<'_>, &str)>,
        picked: &BTreeMap<String, String>,
        exec: Option<&str>,
    ) -> Result<Arc<Term>, String> {
        let term = self.spawn_term(cwd, shell, (cols, rows), owner, seat, picked, exec).await?;
        if let Some(why) = term.crashed() {
            self.terms.lock().unwrap().remove(&term.id);
            return Err(why);
        }
        Ok(term)
    }

    /// [`Self::open_term`] keeping a terminal whose process has crashed, for a pane that already
    /// holds what it saved and shows the crash on its screen: a restore and a reload.
    pub(crate) async fn spawn_term(
        &self,
        cwd: String,
        shell: Option<String>,
        (cols, rows): (u16, u16),
        owner: Owner,
        seat: Option<(Seat<'_>, &str)>,
        picked: &BTreeMap<String, String>,
        exec: Option<&str>,
    ) -> Result<Arc<Term>, String> {
        let id = format!("t{}", self.next_id.fetch_add(1, Ordering::SeqCst));
        if let Some((pane, dir)) = seat {
            self.pane_brief(pane, dir);
        }
        let launch = self.term_launch(shell, seat.map(|(pane, _)| pane), picked, exec);
        let callbacks = self.term_callbacks(&id);
        let spawned = {
            let (id, cwd, helper) = (id.clone(), cwd.clone(), self.wheeld.with_file_name(crate::posix_spawn::TTY_HELPER));
            tokio::task::spawn_blocking(move || {
                Term::spawn(id, cwd, launch, (cols.max(1), rows.max(1)), callbacks, &helper)
            })
            .await
        };
        match spawned {
            Ok(Ok(term)) => {
                tracing::info!(term = %id, pid = ?term.pid, %cwd, cols, rows, ?owner, "pty spawned");
                let held = Held {
                    term: term.clone(),
                    owner,
                };
                self.terms.lock().unwrap().insert(id, held);
                Ok(term)
            }
            Ok(Err(e)) => {
                tracing::error!(error = %e, %cwd, "pty spawn failed");
                Err(format!("spawn failed: {e}"))
            }
            Err(e) => Err(format!("spawn task failed: {e}")),
        }
    }

    /// Hand the terminals the last wheeld left running to this one; the layout's restore takes
    /// them over ([`Self::adopt_term`]).
    pub fn set_handoff(&self, path: &std::path::Path) {
        let carried = crate::handoff::read(path);
        *self.carried.lock().unwrap() = carried.into_iter().map(|c| (c.term.id.clone(), c)).collect();
    }

    /// Take over carried terminal `id`, which keeps its id, shell and screen, and keep it as
    /// `owner` says. None when the handoff did not carry it.
    pub(crate) async fn adopt_term(&self, id: &str) -> Option<(Arc<Term>, Option<String>)> {
        let carried = self.carried.lock().unwrap().remove(id)?;
        let owner = carried.owner;
        let (fd, pid) = (carried.term.fd, carried.term.pid);
        let title = carried.term.title.clone();
        let callbacks = self.term_callbacks(id);
        let adopted = tokio::task::spawn_blocking(move || Term::adopt(carried.term, callbacks)).await;
        match adopted {
            Ok(Ok(term)) => {
                tracing::info!(term = %id, pid = ?term.pid, ?owner, alive = term.info().alive, "terminal adopted");
                self.terms_carried.fetch_add(1, Ordering::SeqCst);
                self.terms.lock().unwrap().insert(id.to_string(), Held { term: term.clone(), owner });
                Some((term, title))
            }
            Ok(Err(e)) => {
                tracing::error!(term = %id, error = %e, "could not take the terminal over; its shell is hung up");
                crate::handoff::hang_up(fd, pid);
                None
            }
            Err(e) => {
                tracing::error!(term = %id, error = %e, "the take-over task failed");
                None
            }
        }
    }

    /// Take over every carried terminal a client opened (`term_open`), and hang up the carried
    /// pane terminals no pane took. Run once the layout's restore has taken its panes'.
    pub(crate) async fn finish_handoff(&self) {
        let clients: Vec<String> = self
            .carried
            .lock()
            .unwrap()
            .values()
            .filter(|c| c.owner == Owner::Client)
            .map(|c| c.term.id.clone())
            .collect();
        for id in clients {
            self.adopt_term(&id).await;
        }
        for (id, left) in self.carried.lock().unwrap().drain() {
            tracing::warn!(term = %id, pid = ?left.term.pid, "no pane holds the carried terminal; its shell is hung up");
            crate::handoff::hang_up(left.term.fd, left.term.pid);
        }
    }

    /// Freeze every terminal for a re-exec ([`Term::freeze`]). A terminal that cannot be frozen
    /// is left out: its PTY closes at the exec and its shell is hung up, as a restart did before.
    /// Blocking.
    pub(crate) fn freeze_terms(&self) -> Vec<crate::handoff::Carried> {
        let held: Vec<(Arc<Term>, Owner)> = self
            .terms
            .lock()
            .unwrap()
            .values()
            .map(|h| (h.term.clone(), h.owner))
            .collect();
        let mut carried = Vec::new();
        for (term, owner) in held {
            match term.freeze() {
                Ok(frozen) => {
                    tracing::info!(term = %frozen.id, pid = ?frozen.pid, fd = frozen.fd, screen_bytes = frozen.screen.len(), exited = ?frozen.exited, ?owner, "terminal frozen");
                    carried.push(crate::handoff::Carried { owner, term: frozen });
                }
                Err(e) => tracing::error!(term = %term.id, error = %e, "could not freeze the terminal; it ends with this wheeld"),
            }
        }
        carried
    }

    /// What a terminal tells the daemon: its title, and that its programs' status changed.
    fn term_callbacks(&self, id: &str) -> (crate::pty::OnTitle, crate::pty::OnStatus) {
        let on_title: crate::pty::OnTitle = Box::new({
            let (me, term) = (self.me.clone(), id.to_string());
            move |title| {
                if let Some(state) = me.upgrade() {
                    state.retitle(title, |_, kind| matches!(kind, wheel_proto::PaneKind::Terminal { term: t, .. } if *t == term));
                }
            }
        });
        // Called from the terminal's reader thread, which must go back to reading: it marks a
        // refresh due and one task runs it, so a burst of reports (a progress bar) is one refresh.
        let on_status: crate::pty::OnStatus = Box::new({
            let (me, runtime) = (self.me.clone(), tokio::runtime::Handle::current());
            let due = Arc::new(std::sync::atomic::AtomicBool::new(false));
            move || {
                if due.swap(true, Ordering::SeqCst) {
                    return;
                }
                let (me, due) = (me.clone(), due.clone());
                runtime.spawn(async move {
                    due.store(false, Ordering::SeqCst);
                    if let Some(state) = me.upgrade() {
                        state.refresh_statuses();
                        state.record_term_ends();
                    }
                });
            }
        });
        (on_title, on_status)
    }

    /// Replace how long agents take to restart and how long `start_pane` waits for one. Tests
    /// shorten these; the daemon runs on the defaults.
    pub fn set_agent_timing(&self, timing: AgentTiming) {
        *self.agent_timing.lock().unwrap() = timing;
    }

    /// Start agent `name` of the agent called `agent` for `pane`, in `cwd`, with the person's configuration for it (or
    /// `start.home`, else the agent's `agent.<name>.home` setting) and Wheel's brief.
    /// `start.conversation` is one to resume: the one a restored pane saved, or one switched over
    /// from a terminal. One that does not reopen falls through to a new one.
    pub(crate) fn spawn_agent(
        &self,
        name: &str,
        (pane, agent): (&str, &str),
        cwd: &str,
        start: AgentStart,
    ) -> Result<(), String> {
        let AgentStart {
            conversation,
            fork,
            home,
            context,
            steps,
            model,
            permissions,
            env: picked,
        } = start;
        let command = self.agent_ready(agent)?.command;
        let harness = Harness::parse(agent).ok_or_else(|| format!("no agent {agent}"))?;
        let config = AgentConfig {
            agent: harness,
            command,
            cwd: cwd.into(),
            home: home.map(PathBuf::from).or_else(|| self.agent_home(agent)),
            brief: Some(crate::brief::text(
                pane,
                name,
                &self.pane_brief(pane, cwd),
                &self.guidance_for(agent),
            )),
            env: {
                let mut env = self.agent_env(pane);
                env.extend(picked);
                env
            },
            restored: conversation.is_some(),
            conversation,
            fork,
            context,
            steps,
            on_saved: Some(Arc::new({
                let me = self.me.clone();
                move || {
                    if let Some(state) = me.upgrade() {
                        state.conversations_changed();
                    }
                }
            })),
            on_message: Some(Arc::new({
                let me = self.me.clone();
                move || {
                    if let Some(state) = me.upgrade() {
                        state.save_soon();
                    }
                }
            })),
            carried: crate::agent::Carried::new(
                self.unfinished.lock().unwrap().get(pane).cloned().unwrap_or_default(),
                self.turn_ended.lock().unwrap().get(pane).cloned(),
            ),
            restart: self.agent_timing.lock().unwrap().restart,
            model,
            permissions,
            uploads: self.agent_uploads_dir(),
            models_file: self.models_file(harness),
            on_build_failed: Some(Arc::new({
                let failures = self.build_failures.clone();
                let agent = name.to_string();
                move |command: &str| {
                    tracing::info!(%agent, command, "agent build failed");
                    let _ = failures.send((agent.clone(), command.to_string()));
                }
            })),
            on_file_written: Some(Arc::new({
                let me = self.me.clone();
                let (pane, cwd) = (pane.to_string(), cwd.to_string());
                move |path: &str| {
                    if let Some(state) = me.upgrade() {
                        state.artifact_written_by(&pane, &cwd, path);
                    }
                }
            })),
        };
        // Two agents writing one transcript would fork it. The locks stay held through the insert,
        // so a second start of the same conversation sees this one.
        let claims = self.switching_into.lock().unwrap();
        let mut agents = self.agents.lock().unwrap();
        if let Some(id) = &config.conversation {
            if let Some(holder) = crate::agents::conversation_holder(&claims, &agents, id, name) {
                return Err(format!("agent {holder} is already in conversation {id}; starting another agent in it would fork it"));
            }
        }
        let agent = Agent::start(
            name.into(),
            Some(pane.into()),
            config,
            self.perms.clone(),
            self.global.clone(),
        );
        agents.insert(name.into(), agent.clone());
        drop((agents, claims));
        // The agent holds them now.
        self.unfinished.lock().unwrap().remove(pane);
        self.turn_ended.lock().unwrap().remove(pane);
        // After the insert, which the zones' task checks to know the agent is still this one.
        self.watch_zones(pane, &agent);
        self.agent_added.send_replace(());
        Ok(())
    }

    /// End an agent for good; its agent process is killed.
    pub(crate) fn end_agent(&self, name: &str) {
        let agent = self.agents.lock().unwrap().remove(name);
        self.drop_card_pages(name, 0);
        if let Some(agent) = agent {
            self.voice_ended(&agent);
            agent.stop(&self.perms);
        }
    }

    /// [`AppState::end_agent`], returning once the agent's process is gone.
    pub(crate) async fn end_agent_wait(&self, name: &str) {
        let agent = self.agents.lock().unwrap().remove(name);
        self.drop_card_pages(name, 0);
        if let Some(agent) = agent {
            self.voice_ended(&agent);
            agent.stop_and_wait(&self.perms).await;
        }
    }

    /// End every agent; their agent processes are killed. A daemon
    /// that stops serving without its process ending (an in-process restart in a test) calls this
    /// first, so its agents do not outlive it.
    pub fn stop_agents(&self) {
        self.keep_agent_permissions();
        let agents: Vec<_> = self
            .agents
            .lock()
            .unwrap()
            .drain()
            .map(|(_, s)| s)
            .collect();
        for agent in agents {
            agent.stop(&self.perms);
        }
    }

    /// Kill every terminal's shell and all that runs under it, returning once none does. For a
    /// test about to remove the folder they write in: wheeld's own exit only hangs them up.
    #[doc(hidden)]
    pub fn end_terminals(&self) {
        let shells: Vec<u32> = self
            .terms
            .lock()
            .unwrap()
            .values()
            .filter(|held| held.term.end().is_none())
            .filter_map(|held| held.term.pid)
            .collect();
        crate::procs::end_trees(&shells);
    }

    /// Let a request in, or say what to refuse it with. Browsers always send Origin and native
    /// clients never do, so no web page gets a shell or an agent; everyone else needs the
    /// token. `via` names the route in the log.
    pub(crate) fn admit(
        &self,
        via: &str,
        headers: &HeaderMap,
        token: Option<&str>,
        listener: Listener,
    ) -> Result<Caller, StatusCode> {
        if let Some(origin) = headers.get("origin") {
            tracing::warn!(via, ?origin, "refused: browser origin");
            return Err(StatusCode::FORBIDDEN);
        }
        self.check_token(via, token, listener)
    }

    /// Let a request carrying `token` in, or refuse it with 401. The local listener takes the
    /// token file's token; the remote one takes a paired device's credential and nothing else.
    pub(crate) fn check_token(
        &self,
        via: &str,
        token: Option<&str>,
        listener: Listener,
    ) -> Result<Caller, StatusCode> {
        let admitted = match (listener, token) {
            (_, None) => None,
            (Listener::Local, Some(t)) if self.is_local_token(t) => Some(Caller::Local),
            (Listener::Local, Some(t)) => crate::tokens::Child::of(t, &self.token).map(Caller::Child),
            (Listener::Remote(_), Some(t)) => self.devices.authenticate(t, None).map(Caller::Device),
            (Listener::Tailnet(connection), Some(t)) => self
                .tailnet
                .node_of(connection)
                .and_then(|node| self.devices.authenticate(t, Some(&node)))
                .map(Caller::Device),
        };
        if let Some(Caller::Device(id)) = &admitted {
            self.links.bind(listener, id);
        }
        admitted.ok_or_else(|| {
            tracing::warn!(via, ?listener, "refused: missing or wrong token");
            StatusCode::UNAUTHORIZED
        })
    }

    fn is_local_token(&self, token: &str) -> bool {
        !token.is_empty() && crate::tokens::same(token, &self.token)
    }

    /// The token a browser is given in place of `caller`'s for page `pane`.
    pub(crate) fn page_token(&self, pane: &str, caller: &Caller) -> String {
        let device = match caller {
            Caller::Device(id) => Some(id.as_str()),
            Caller::Local | Caller::Child(_) => None,
        };
        crate::tokens::page(pane, device, &self.token)
    }

    /// Who a page token for `pane` was given to, when `listener` takes it.
    pub(crate) fn page_caller(&self, pane: &str, token: &str, listener: Listener) -> Option<Caller> {
        let device = crate::tokens::page_of(token, pane, &self.token)?;
        let caller = match (listener, device) {
            (Listener::Local, None) => Caller::Local,
            (Listener::Remote(_), Some(id)) if self.devices.holds(id, None) => Caller::Device(id.to_string()),
            (Listener::Tailnet(connection), Some(id)) if self.devices.holds(id, Some(&self.tailnet.node_of(connection)?)) => {
                Caller::Device(id.to_string())
            }
            _ => return None,
        };
        if let Caller::Device(id) = &caller {
            self.links.bind(listener, id);
        }
        Some(caller)
    }

    /// Whether `token` is one of this wheeld's own, whichever listener takes it.
    pub(crate) fn is_wheel_token(&self, pane: &str, token: &str) -> bool {
        self.is_local_token(token)
            || self.devices.issued(token)
            || crate::tokens::Child::of(token, &self.token).is_some()
            || crate::tokens::page_of(token, pane, &self.token).is_some()
    }

    /// Tell every client the paired devices changed.
    pub(crate) fn devices_changed(&self) {
        let _ = self.global.send(ServerMsg::DevicesChanged {
            devices: self.devices.list(),
        });
    }

    pub(crate) fn agent(&self, name: &str) -> Result<Arc<Agent>, String> {
        match self.agents.lock().unwrap().get(name) {
            Some(agent) => Ok(agent.clone()),
            None => Err(format!("no agent {name}")),
        }
    }

    pub(crate) fn term(&self, id: &str) -> Option<Arc<Term>> {
        self.terms.lock().unwrap().get(id).map(|h| h.term.clone())
    }

    /// Size a terminal to what `peer` asked, making it the newest request.
    fn request_size(&self, peer: SocketAddr, id: &str, cols: u16, rows: u16) -> anyhow::Result<()> {
        let term = self
            .term(id)
            .ok_or_else(|| anyhow::anyhow!("no terminal {id}"))?;
        let mut sizes = self.term_sizes.lock().unwrap();
        let asked = sizes.entry(id.to_string()).or_default();
        asked.retain(|(p, _, _)| *p != peer);
        asked.push((peer, cols, rows));
        term.resize(cols, rows)
    }

    /// Drop `peer`'s size request from one terminal, or from all of them, and give each
    /// terminal the size of the newest request left. A terminal nobody asks for keeps its size.
    fn release_sizes(&self, peer: SocketAddr, only: Option<&str>) {
        let mut sizes = self.term_sizes.lock().unwrap();
        let ids: Vec<String> = sizes
            .iter()
            .filter(|(id, _)| only.is_none_or(|o| o == id.as_str()))
            .filter(|(_, asked)| asked.iter().any(|(p, _, _)| *p == peer))
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            let asked = sizes.get_mut(&id).expect("listed above");
            asked.retain(|(p, _, _)| *p != peer);
            let Some(&(next, cols, rows)) = asked.last() else {
                sizes.remove(&id);
                continue;
            };
            match self.term(&id) {
                Some(term) => {
                    tracing::info!(%peer, term = %id, cols, rows, restored_to = %next, "resize");
                    if let Err(e) = term.resize(cols, rows) {
                        tracing::warn!(term = %id, error = %e, "restoring size failed");
                    }
                }
                None => {
                    sizes.remove(&id);
                }
            }
        }
    }

    /// Forget a `term_open` terminal whose exit a client has just been sent. Clients already
    /// streaming it hold their own reference and get the exit too; attaching later finds nothing.
    pub(crate) fn exit_delivered(&self, id: &str) {
        let mut terms = self.terms.lock().unwrap();
        if terms.get(id).is_some_and(|h| h.owner == Owner::Client) {
            terms.remove(id);
            tracing::info!(term = %id, "exited terminal dropped");
        }
    }

    /// Hang up a terminal opened with `term_open` and forget it.
    fn term_close(&self, id: &str) -> Result<(), String> {
        let mut terms = self.terms.lock().unwrap();
        match terms.get(id).map(|h| h.owner) {
            None => Err(format!("no terminal {id}")),
            Some(Owner::Pane) => Err(format!(
                "terminal {id} belongs to a pane; close the pane or change its kind instead"
            )),
            Some(Owner::Client) => {
                if let Some(held) = terms.remove(id) {
                    held.term.kill();
                }
                tracing::info!(term = %id, "term closed");
                Ok(())
            }
        }
    }

    /// The daemon's state under `req`. Callers asking at once share one build: one waits on the
    /// build under way, then takes the next one when it began after they asked, so no caller gets
    /// state from before its ask, and a burst of asks (clients lagging together, every agent's
    /// CLI) builds once.
    async fn status(self: &Arc<Self>, req: Option<u64>) -> ServerMsg {
        let asked = std::time::Instant::now();
        let mut built = self.status_built.lock().await;
        let mut msg = match &*built {
            Some((began, msg)) if *began >= asked => msg.clone(),
            _ => {
                let began = std::time::Instant::now();
                let msg = self.build_status().await;
                let n = self.status_builds.fetch_add(1, Ordering::SeqCst) + 1;
                tracing::debug!(builds = n, ms = began.elapsed().as_millis() as u64, "status built");
                *built = Some((began, msg.clone()));
                msg
            }
        };
        drop(built);
        if let ServerMsg::Status { req: under, .. } = &mut msg {
            *under = req;
        }
        msg
    }

    pub(crate) async fn build_status(self: &Arc<Self>) -> ServerMsg {
        let req = None;
        let mut terms: Vec<_> = self
            .terms
            .lock()
            .unwrap()
            .values()
            .map(|h| h.term.info())
            .collect();
        terms.sort_by(|a, b| a.id.cmp(&b.id));
        let (Spaces { spaces, sessions }, layout_rev) = self.listing_at();
        let dirs: Vec<std::path::PathBuf> = spaces.iter().map(|s| s.dir().into()).collect();
        // Reading a project folder can stall on a guarded or synced volume.
        let scanner = self.clone();
        let agents = tokio::task::spawn_blocking(move || scanner.agent_status(&dirs))
            .await
            .unwrap_or_default();
        // The reply waits at most 300 ms for a guarded folder that has not answered (host.rs); keep
        // even that off the async threads.
        let mut host = tokio::task::spawn_blocking(crate::host::access)
            .await
            .unwrap_or_default();
        self.identify(&mut host);
        let requests = self.requests.lock().unwrap().clone();
        let (voice, voice_agent) = match self.voiced.lock().unwrap().values().max_by_key(|v| v.call) {
            Some(v) => (Some(v.agent.name.clone()), v.voice.info()),
            None => (None, None),
        };
        ServerMsg::Status {
            req,
            tailnet: self.tailnet.info(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            protocol: wheel_proto::PROTOCOL_VERSION,
            compat: wheel_proto::COMPAT,
            ops: wheel_proto::offered().map(str::to_owned).collect(),
            quiet_ops: wheel_proto::QUIET_OPS.iter().map(|op| (*op).to_owned()).collect(),
            leases: self.leases.holders(),
            voice,
            voice_agent,
            uptime_secs: self.started.elapsed().as_secs(),
            log_path: self.log_path.clone(),
            terms,
            perms: self.perms.list(),
            spaces,
            sessions,
            layout_saves: self.saves.load(Ordering::SeqCst),
            layout_rev,
            requests,
            watches: self.watches(),
            reloads: self.reload_marks(),
            refreshes: self.refreshes().await,
            usage_board: Box::new(self.usage_board()),
            title_buttons: self.title_button_lists().await,
            views: self.view_lists().await,
            agents,
            shell_integration: self.shell_problem.lock().unwrap().clone(),
            login_path: self.login_path.lock().unwrap().clone(),
            logs: Box::new(self.logship.status(&self.push_url())),
            host: Box::new(host),
            streams: self.streams.statuses(),
            strips: self.strips(),
        }
    }

    /// This wheeld's id, `status.host.id`.
    pub fn server_id(&self) -> &str {
        &self.server_id
    }

    /// This wheeld's name for people: the `server.name` setting, else the machine's hostname.
    pub(crate) fn server_name(&self) -> String {
        self.setting(crate::settings::SERVER_NAME, None)
            .ok()
            .filter(|n| !n.is_empty())
            .or_else(crate::remote::hostname)
            .unwrap_or_default()
    }

    /// The largest file an upload may be, in bytes, from this machine's `uploads.file_limit`.
    pub(crate) fn upload_limit(&self) -> u64 {
        self.setting(crate::settings::UPLOAD_FILE_LIMIT, None)
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map_or(wheel_proto::UPLOAD_MAX_BYTES, |mb| mb << 20)
    }

    /// Fill in who this wheeld is: its id, its name and colour from this machine's settings, and
    /// its platform (ADR-0057).
    fn identify(&self, host: &mut wheel_proto::HostAccess) {
        use crate::settings::SERVER_COLOR;
        host.id = self.server_id.clone();
        host.name = self.server_name();
        host.color = self
            .setting(SERVER_COLOR, None)
            .ok()
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| crate::identity::default_color(&self.server_id).to_string());
        host.icon = self.setting(crate::settings::SERVER_ICON, None).unwrap_or_default();
        host.platform = crate::identity::platform();
        host.pid = std::process::id();
        host.terms_carried = self.terms_carried.load(Ordering::SeqCst);
        host.upload_limit_mb = (self.upload_limit() >> 20) as u32;
    }

    /// The log store's push URL from this machine's file, for this instance; empty when none is set.
    fn push_url(&self) -> String {
        self.instance_setting("logs", "push_url", crate::settings::Accepts::PushUrl)
            .unwrap_or_default()
    }

    /// Send every log line waiting to the log store, as the daemon's timer does. Blocking.
    pub fn ship_now(&self) {
        // Shipping off: nothing to send, so no pass (which first waits on the log writer).
        if self.push_url().is_empty() {
            return;
        }
        self.logship.ship(|| {
            // The URL first: a pass that sees a URL also sees any retry set before it.
            let url = self.push_url();
            let retry = self
                .setting(crate::settings::LOGS_RETRY_S, None)
                .ok()
                .and_then(|s| s.parse().ok())
                .map_or(crate::logship::SHIP_EVERY, Duration::from_secs);
            (url, retry)
        });
    }
}

/// How often the store deletes values past their delete-after time.
const STORE_SWEEP: Duration = Duration::from_secs(60);

/// How often the daemon looks for artifacts whose lifetime is over.
const ARTIFACT_SWEEP: Duration = Duration::from_secs(30);

/// How often devices whose time is over are removed; each request checks its own at once.
const DEVICE_SWEEP: Duration = Duration::from_secs(60);

/// Serve clients on `listener` until the process ends.
pub async fn serve(listener: TcpListener, state: Arc<AppState>) -> anyhow::Result<()> {
    let mut address = listener.local_addr()?;
    if address.ip().is_unspecified() {
        address.set_ip(std::net::Ipv4Addr::LOCALHOST.into());
    }
    let _ = state.local_address.set(address);
    // A browser profile left by a wheeld that ended during a render.
    let _ = std::fs::remove_dir_all(state.instance_dir.join(crate::headless_web::PROFILES_DIR));
    crate::status::follow(state.clone());
    state.follow_agent_titles();
    crate::push::follow(state.clone());
    crate::activity::follow(state.clone());
    crate::hooks::follow(state.clone());
    state.sync_settings_watch();
    state.sync_plugin_watch();
    state.builtins_catch_up();
    state.sync_page_files();
    let shipper = state.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(crate::logship::SHIP_EVERY);
        loop {
            tick.tick().await;
            // A push blocks on the network, so it runs off the async runtime's threads.
            let shipper = shipper.clone();
            if let Err(e) = tokio::task::spawn_blocking(move || shipper.ship_now()).await {
                tracing::error!(error = %e, "the log shipper panicked");
            }
        }
    });
    let devices = state.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(DEVICE_SWEEP);
        loop {
            tick.tick().await;
            let gone = devices.devices.sweep(&devices.links.devices());
            for id in &gone {
                devices.links.cut(id);
            }
            if !gone.is_empty() {
                devices.devices_changed();
            }
        }
    });
    let sweeper = state.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(ARTIFACT_SWEEP);
        loop {
            tick.tick().await;
            // The sweep reads and deletes files, so it runs off the async runtime's threads.
            let sweeper = sweeper.clone();
            if let Err(e) = tokio::task::spawn_blocking(move || sweeper.artifact_sweep()).await {
                tracing::error!(error = %e, "the artifact sweep panicked");
            }
        }
    });
    if let Ok(store) = state.store.clone() {
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(STORE_SWEEP);
            loop {
                tick.tick().await;
                let queued = store.run(Box::new(|store| match store.sweep() {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(deleted = n, "store sweep"),
                    Err(e) => tracing::warn!(error = %e, "store sweep failed"),
                }));
                if let Err(why) = queued {
                    tracing::warn!(%why, "store sweep not queued");
                }
            }
        });
    }
    // Frames are small and answered one by one: Nagle's coalescing would only hold them back.
    let listener = axum::serve::ListenerExt::tap_io(listener, |tcp| {
        if let Err(e) = tcp.set_nodelay(true) {
            tracing::debug!(error = %e, "cannot set TCP_NODELAY on a connection");
        }
    });
    axum::serve(
        listener,
        app(state, Listener::Local).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

/// The routes every listener serves, the local one and the remote one alike, so a token means the
/// same thing on both.
pub(crate) fn app(state: Arc<AppState>, listener: Listener) -> Router {
    let routes = Router::new()
        .route("/ws", get(upgrade))
        .route("/stream", get(stream_relay))
        .with_state(state.clone())
        .merge(crate::web::router(state.clone()))
        .merge(crate::uploads::router(state.clone()))
        .merge(crate::render::router(state.clone()))
        .merge(crate::pane_feed::router(state.clone()))
        .merge(crate::term_stream::router(state.clone()))
        .merge(crate::files::router(state.clone()))
        .merge(crate::mcp::router(state.clone()))
        .merge(crate::store_feed::router(state.clone()));
    // The rewrite runs before `routes` routes, so a mirror's page requests reach its source's.
    let routed = Router::new()
        .fallback_service(routes)
        .layer(axum::middleware::map_request_with_state(state, crate::web::mirror_to_source));
    match listener {
        // Which connection a request came on is only known to the listener's own middleware.
        Listener::Tailnet(_) | Listener::Remote(_) => routed,
        _ => routed.layer(axum::Extension(listener)),
    }
}

async fn upgrade(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    axum::Extension(listener): axum::Extension<Listener>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    tailnet: Option<axum::Extension<crate::tailnet::Peer>>,
) -> Response {
    let via = format!("ws {peer}");
    // A phone with no credential yet presents its pairing token as `pair`, with its own name; the
    // daemon spends the token and sends the credential as the connection's first frame.
    if let Some(pair) = query.get("pair") {
        if listener == Listener::Local {
            tracing::warn!(via, "refused: a pairing token is for the remote and tailnet listeners");
            return StatusCode::UNAUTHORIZED.into_response();
        }
        if headers.get("origin").is_some() {
            tracing::warn!(via, "refused: browser origin");
            return StatusCode::FORBIDDEN.into_response();
        }
        let name = query.get("name").map(String::as_str).unwrap_or_default();
        // On the tailnet WhoIs has already said who this is, so the node needs no code.
        let paired = match (&tailnet, listener) {
            (Some(peer), Listener::Tailnet(_)) => {
                let name = match name {
                    "" => peer.caller.name.as_str(),
                    name => name,
                };
                state.devices.enroll(&peer.caller.node, name)
            }
            _ => state.devices.redeem(pair, name),
        };
        return match paired {
            Ok((id, credential)) => {
                tracing::info!(via, device = %id, "paired a device");
                state.links.bind(listener, &id);
                accept(ws, state, peer, Caller::Device(id), Some(credential))
            }
            Err(why) => {
                tracing::warn!(via, why, "refused: pairing");
                // The client shows this text: a pairing refusal says what the person can do.
                (StatusCode::UNAUTHORIZED, why.to_string()).into_response()
            }
        };
    }
    let caller = match state.admit(
        &via,
        &headers,
        query.get("token").map(String::as_str),
        listener,
    ) {
        Ok(caller) => caller,
        Err(status) => return status.into_response(),
    };
    accept(ws, state, peer, caller, None)
}

/// Answer the handshake with a connection already subscribed to the daemon's events: a client may
/// act on the answer at once, and a change made from then on must reach it.
fn accept(ws: WebSocketUpgrade, state: Arc<AppState>, peer: SocketAddr, caller: Caller, credential: Option<String>) -> Response {
    let events = state.global.subscribe();
    ws.on_upgrade(move |socket| connection(socket, events, state, peer, caller, credential))
}

/// `/stream?pane=&stream=&token=`: plugin pane `pane`'s video stream (ADR-0053) relayed over a WebSocket, for a client
/// on another machine, which cannot open the backend's unix socket. Binary messages carry the socket's bytes both
/// ways, unchanged; the token and the pane's grant are checked as `/ws` and `plugin_stream` check them.
async fn stream_relay(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    axum::Extension(listener): axum::Extension<Listener>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let via = format!("stream {peer}");
    let caller = match state.admit(&via, &headers, query.get("token").map(String::as_str), listener) {
        Ok(caller) => caller,
        Err(status) => return status.into_response(),
    };
    let (Some(pane), Some(stream)) = (query.get("pane"), query.get("stream")) else {
        return (StatusCode::BAD_REQUEST, "pane= and stream= are required").into_response();
    };
    if let Caller::Child(child) = &caller {
        if let Err(why) = state.child_may_be(child, pane) {
            tracing::warn!(%peer, ?caller, %why, "refused: a child's token");
            return (StatusCode::FORBIDDEN, why).into_response();
        }
    }
    let path = match state.plugin_stream(pane, stream).await {
        Ok(path) => path,
        Err(why) => return (StatusCode::FORBIDDEN, why).into_response(),
    };
    let stream = stream.clone();
    ws.on_upgrade(move |socket| relay_stream(socket, path, stream, peer))
}

/// Copies bytes between `socket` and the backend's stream socket at `path` until either side ends.
async fn relay_stream(socket: WebSocket, path: PathBuf, stream: String, peer: SocketAddr) {
    let unix = match tokio::net::UnixStream::connect(&path).await {
        Ok(unix) => unix,
        Err(e) => {
            tracing::warn!(%peer, stream, error = %e, "stream relay: the backend's socket did not open");
            return;
        }
    };
    tracing::info!(%peer, stream, "stream relay opened");
    let (sink, from_client) = socket.split();
    let from_client = from_client.take_while(|m| std::future::ready(m.is_ok())).filter_map(|m| std::future::ready(m.ok()));
    pump(sink, from_client, unix).await;
    tracing::info!(%peer, stream, "stream relay closed");
}

/// The relay's two copies: `unix`'s bytes out as binary messages on `sink`, and binary messages from
/// `from_client` into `unix`, until a side ends or a close arrives.
async fn pump<S, R>(mut sink: S, mut from_client: R, unix: tokio::net::UnixStream)
where
    S: futures_util::Sink<Message> + Unpin,
    R: futures_util::Stream<Item = Message> + Unpin,
{
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut from_backend, mut to_backend) = unix.into_split();
    let up = async {
        let mut buffer = vec![0u8; 1 << 16];
        loop {
            match from_backend.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if sink.send(Message::Binary(buffer[..n].to_vec().into())).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = sink.close().await;
    };
    let down = async {
        while let Some(message) = from_client.next().await {
            match message {
                Message::Binary(bytes) => {
                    if to_backend.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
    };
    tokio::select! {
        _ = up => {}
        _ = down => {}
    }
}

async fn connection(
    socket: WebSocket,
    mut global: broadcast::Receiver<ServerMsg>,
    state: Arc<AppState>,
    peer: SocketAddr,
    caller: Caller,
    credential: Option<String>,
) {
    // A local connection is mostly a short-lived `wheel` command, thousands a day; the Mac app
    // announces itself with its own "Mac app attached" line, and a paired device is worth a line.
    match &caller {
        Caller::Local | Caller::Child(_) => tracing::debug!(%peer, ?caller, "ws connect"),
        Caller::Device(_) => tracing::info!(%peer, ?caller, "ws connect"),
    }
    let _open = state.connections.token();
    let mut stopping = state.stopping.subscribe();
    let mut stopped = false;
    let (mut sink, mut stream) = socket.split();
    let (out, mut out_rx) = mpsc::channel::<ServerMsg>(OUTBOX);
    let device = match &caller {
        Caller::Device(id) => Some(id.clone()),
        Caller::Local | Caller::Child(_) => None,
    };
    // Subscribed before the device is counted as connected: a revoke from here on closes this
    // connection, and one that already happened is seen right below.
    let mut revoked = state.revoked.subscribe();
    if let Some(id) = &device {
        if state.devices.name(id).is_none() {
            tracing::warn!(%peer, device = %id, "device revoked before its connection opened; closing it");
            return;
        }
        if let Some(credential) = credential.clone() {
            let _ = out
                .send(ServerMsg::Paired {
                    device: id.clone(),
                    credential,
                    server: state.server_id.clone(),
                })
                .await;
        }
        state.devices.opened(id);
        let _ = state.global.send(ServerMsg::DeviceConnected {
            device: id.clone(),
            name: state.devices.name(id).unwrap_or_default(),
            address: peer.ip().to_string(),
            paired: credential.is_some(),
        });
        state.devices_changed();
    }
    let to_device = device.is_some();
    let writer_state = state.clone();
    let writer = tokio::spawn(async move {
        let mut written = 0;
        while let Some(mut msg) = out_rx.recv().await {
            if !newest_layout(&mut msg, &mut written, writer_state.layout_rev.load(Ordering::SeqCst), || writer_state.listing_at()) {
                continue;
            }
            // The tailnet login link admits whoever follows it, so only this machine is told it.
            if let (true, ServerMsg::Status { tailnet, .. } | ServerMsg::Remote { tailnet, .. }) = (to_device, &mut msg) {
                tailnet.login_url = None;
            }
            let text = serde_json::to_string(&msg).expect("server messages serialize");
            if sink.send(Message::Text(text.into())).await.is_err() {
                return;
            }
        }
        let _ = sink.close().await;
    });
    // wheeld began stopping before this connection opened: tell this client too.
    if state.connections.is_closed() {
        let _ = out.send(ServerMsg::Stopping).await;
        stopped = true;
    }
    // Every connection sees permission requests and agent state changes, attached or not.
    let global_out = out.clone();
    let global_state = state.clone();
    let local_only = device.is_some();
    let global_task = tokio::spawn(async move {
        loop {
            match global.recv().await {
                // Who is paired, and who connected from where, is for the machine's own clients.
                Ok(ServerMsg::DevicesChanged { .. } | ServerMsg::DeviceConnected { .. } | ServerMsg::TailnetChanged { .. })
                    if local_only => {}
                Ok(msg) => {
                    if global_out.send(msg).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!(%peer, skipped = n, "client fell behind on daemon events; sending a fresh status");
                    if global_out
                        .send(global_state.status(None).await)
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    // One output stream per terminal and agent on this connection; attaching again replaces it.
    let mut forwards: HashMap<String, JoinHandle<()>> = HashMap::new();
    // The files this connection has wheeld watching (`file_watch`).
    let mut watches = crate::files::FileWatches::default();
    // The Files panes this connection has wheeld watching (`fs_watch`).
    let mut fs_watches = crate::fs_pane::FsWatches::default();
    // The Files panes this connection reported unsaved edits in (`panes_dirty`).
    let mut dirty = crate::fs_pane::DirtyPanes::new(state.clone());

    // Read apart from handling: the socket answers a client's ping only while it is being read, and
    // a client drops a link whose pings go unanswered, so a slow request must not stop the reading.
    let (frame_tx, mut frames) = mpsc::channel(OUTBOX);
    let reader = tokio::spawn(async move {
        while let Some(Ok(frame)) = stream.next().await {
            if frame_tx.send(frame).await.is_err() {
                break;
            }
        }
    });

    while !stopped {
        let frame = tokio::select! {
            frame = frames.recv() => match frame {
                Some(frame) => frame,
                None => break,
            },
            // wheeld is stopping: the client is told, then the connection closes below.
            _ = stopping.recv() => {
                let _ = out.send(ServerMsg::Stopping).await;
                stopped = true;
                break;
            }
            // Any revocation: the device is gone from the store when it was this one's.
            _ = revoked.recv(), if device.is_some() => {
                if device.as_deref().is_some_and(|id| state.devices.name(id).is_none()) {
                    tracing::warn!(%peer, ?caller, "device revoked; closing its connection");
                    break;
                }
                continue;
            }
        };
        let Message::Text(text) = frame else { continue };
        // Read once as a value: the journal takes the op, space and pane from it, and the message
        // is read from the same value.
        let raw: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        match ClientMsg::deserialize(&raw) {
            Ok(msg) => {
                let started = Instant::now();
                let reply = handle(&state, msg, &out, &mut forwards, (&mut watches, &mut fs_watches, &mut dirty), peer, &caller).await;
                // What the journal records: an error reply is a failure, any other reply a
                // success, and no reply here (one sent later by a task of its own) is neither.
                let outcome = match &reply {
                    Some(ServerMsg::Error { message, .. }) => Some(Err(message.clone())),
                    Some(_) => Some(Ok(())),
                    None => None,
                };
                let device = match &caller {
                    Caller::Device(id) => state.devices.name(id),
                    Caller::Local | Caller::Child(_) => None,
                };
                let client = match &caller {
                    Caller::Device(_) => "device",
                    Caller::Local if state.mac_apps.is_app(peer) => "mac",
                    Caller::Local | Caller::Child(_) => "local",
                };
                let field = |key: &str| raw.get(key).and_then(|v| v.as_str());
                *state
                    .requests
                    .lock()
                    .unwrap()
                    .entry(format!("{client} {}", field("op").unwrap_or("unknown")))
                    .or_default() += 1;
                state.logship.journal(&crate::logship::Action {
                    op: field("op").unwrap_or("unknown"),
                    client,
                    device: device.as_deref(),
                    // `space_close` alone names its space `id`.
                    space: field("space").or_else(|| {
                        (field("op") == Some("space_close"))
                            .then(|| field("id"))
                            .flatten()
                    }),
                    pane: field("pane"),
                    ok: outcome.as_ref().map(|o| o.is_ok()),
                    ms: started.elapsed().as_millis() as u64,
                    err: outcome
                        .as_ref()
                        .and_then(|o| o.as_ref().err())
                        .map(String::as_str),
                });
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            }
            Err(e) => {
                tracing::warn!(%peer, error = %e, "bad client message");
                let _ = out.send(unparsed_reply(&text, &e)).await;
            }
        }
    }

    let mut ended = Vec::new();
    for (_, task) in forwards {
        task.abort();
        ended.push(task);
    }
    state.renderers.gone(peer);
    state.feeds.gone(peer);
    state.mac_apps.gone(peer);
    let left = state.views.gone(peer);
    state.panes_shown(&left);
    state.title_wake.notify_one();
    state.release_sizes(peer, None);
    state.leases_gone(peer);
    global_task.abort();
    // Its watcher's report task holds a sender of `out` until the watcher goes.
    drop(watches);
    if stopped {
        // Every sender of `out` must be gone for the writer to see the channel close, so that it
        // writes what is queued (`stopping` first among it) and closes the socket.
        ended.push(global_task);
        for task in ended {
            let _ = task.await;
        }
        drop(out);
        let _ = writer.await;
    } else {
        writer.abort();
    }
    reader.abort();
    if let Some(id) = &device {
        state.devices.closed(id);
        state.devices_changed();
    }
    match &device {
        Some(_) => tracing::info!(%peer, "ws close"),
        None => tracing::debug!(%peer, "ws close"),
    }
}

/// Carry out one request and return its reply, or None when a task of its own sends the reply
/// later. The caller journals the request before sending the reply, so a client holding the
/// reply finds its request in the journal.
async fn handle(
    state: &Arc<AppState>,
    msg: ClientMsg,
    out: &mpsc::Sender<ServerMsg>,
    forwards: &mut HashMap<String, JoinHandle<()>>,
    (watches, fs_watches, dirty): (&mut crate::files::FileWatches, &mut crate::fs_pane::FsWatches, &mut crate::fs_pane::DirtyPanes),
    peer: SocketAddr,
    caller: &Caller,
) -> Option<ServerMsg> {
    if let Caller::Child(child) = caller {
        if let Some((req, why)) = state.child_refusal(child, &msg) {
            tracing::warn!(%peer, ?caller, %why, "refused: a child's token");
            return Some(failed(req, why));
        }
    }
    let reply = match msg {
        ClientMsg::ServerReexec { req } if matches!(caller, Caller::Device(_)) => {
            tracing::warn!(%peer, ?caller, "refused: a restart is asked from this machine");
            Some(failed(req, "wheeld is restarted from the machine it runs on".to_string()))
        }
        ClientMsg::ServerUpdate { req } if matches!(caller, Caller::Device(_)) => {
            tracing::warn!(%peer, ?caller, "refused: an update is asked from this machine");
            Some(failed(req, "wheeld is updated from the machine it runs on or over ssh".to_string()))
        }
        ClientMsg::ServerUpdate { req } => {
            // systemd takes the step in well under a second; it re-executes this wheeld later.
            let started = tokio::task::spawn_blocking(crate::host::start_update).await.unwrap_or_else(|e| Err(e.to_string()));
            match started {
                Ok(()) => {
                    tracing::info!(%peer, "update to the staged version started");
                    req.map(|req| ServerMsg::Ok { req })
                }
                Err(why) => {
                    tracing::warn!(%peer, %why, "update refused");
                    Some(failed(req, why))
                }
            }
        }
        ClientMsg::ServerReexec { req } => {
            tracing::info!(%peer, "re-exec asked");
            // The same path as `kill -USR1`: main stops serving, freezes the terminals and execs.
            unsafe { libc::kill(libc::getpid(), libc::SIGUSR1) };
            req.map(|req| ServerMsg::Ok { req })
        }
        ClientMsg::PairingIssue { .. }
        | ClientMsg::PairingCancel { .. }
        | ClientMsg::DeviceList { .. }
        | ClientMsg::DeviceRevoke { .. }
        | ClientMsg::DeviceAllow { .. }
        | ClientMsg::TailnetSet { .. }
        | ClientMsg::WindowOffer {}
        | ClientMsg::WindowAnswer { .. }
        | ClientMsg::Window { .. }
            if matches!(caller, Caller::Device(_)) =>
        {
            let req = match &msg {
                ClientMsg::PairingIssue { req }
                | ClientMsg::PairingCancel { req, .. }
                | ClientMsg::DeviceList { req }
                | ClientMsg::DeviceRevoke { req, .. }
                | ClientMsg::DeviceAllow { req, .. }
                | ClientMsg::TailnetSet { req, .. }
                | ClientMsg::Window { req, .. } => *req,
                _ => None,
            };
            tracing::warn!(%peer, ?caller, "refused: pairing and windows are managed from this machine");
            Some(failed(
                req,
                "pairing, devices and windows are managed from the machine wheeld runs on"
                    .to_string(),
            ))
        }
        ClientMsg::PairingIssue { req } => req.map(|req| {
            let (token, expires_ms) = state.devices.issue();
            tracing::info!(%peer, expires_ms, "pairing token issued");
            ServerMsg::Pairing {
                req,
                token,
                expires_ms,
            }
        }),
        ClientMsg::PairingCancel { req, token } => {
            let dropped = state.devices.cancel(&token);
            tracing::info!(%peer, dropped, "pairing token cancelled");
            req.map(|req| ServerMsg::Ok { req })
        }
        ClientMsg::DeviceList { req } => req.map(|req| ServerMsg::Devices {
            req,
            devices: state.devices.list(),
        }),
        ClientMsg::DeviceRevoke { req, id } => {
            let gone = state.devices.revoke(&id);
            if !gone.is_empty() {
                for id in gone {
                    tracing::info!(%peer, device = %id, cut = state.links.cut(&id), "device revoked");
                    let _ = state.revoked.send(id);
                }
                state.devices_changed();
                req.map(|req| ServerMsg::Ok { req })
            } else {
                Some(failed(req, format!("no paired device {id}")))
            }
        }
        ClientMsg::DeviceAllow { req, id } => {
            if state.devices.allow(&id) {
                tracing::info!(%peer, device = %id, "revoked tailnet device allowed again");
                state.devices_changed();
                req.map(|req| ServerMsg::Ok { req })
            } else {
                Some(failed(req, format!("no revoked tailnet device {id}")))
            }
        }
        ClientMsg::TailnetSet { req, enabled } => {
            let via = format!("tailnet set {enabled}");
            match settings_changed(state, req, "server.tailnet.enabled", &via, || state.tailnet_set(enabled)) {
                Some(ServerMsg::Settings { .. }) => req.map(|req| ServerMsg::Ok { req }),
                other => other,
            }
        }
        ClientMsg::PushRegister { req, token } => {
            let token = token.trim().to_ascii_lowercase();
            let valid = !token.is_empty()
                && token.len() <= 200
                && token.chars().all(|c| c.is_ascii_hexdigit());
            match (caller, valid) {
                (Caller::Local | Caller::Child(_), _) => Some(failed(
                    req,
                    "a push token belongs to a paired phone; register it from the phone".into(),
                )),
                (_, false) => Some(failed(req, "a push token is hexadecimal".into())),
                (Caller::Device(id), true) => {
                    if state.devices.set_push_token(id, Some(token)) {
                        tracing::info!(%peer, device = %id, "push token registered");
                        req.map(|req| ServerMsg::Ok { req })
                    } else {
                        Some(failed(req, "the daemon could not keep the push token".into()))
                    }
                }
            }
        }
        ClientMsg::ActivityRegister { req, token, session } => {
            let token = token.trim().to_ascii_lowercase();
            let valid = !token.is_empty()
                && token.len() <= 400
                && token.chars().all(|c| c.is_ascii_hexdigit());
            match (caller, valid) {
                (Caller::Local | Caller::Child(_), _) => Some(failed(
                    req,
                    "a Live Activity token belongs to a paired phone; register it from the phone".into(),
                )),
                (_, false) => Some(failed(req, "a Live Activity token is hexadecimal".into())),
                (Caller::Device(id), true) => {
                    if state.devices.set_activity_token(id, session.as_deref(), Some(token)) {
                        tracing::info!(%peer, device = %id, session = session.as_deref().unwrap_or("start"), "live activity token registered");
                        state.activity_poke();
                        req.map(|req| ServerMsg::Ok { req })
                    } else {
                        Some(failed(req, "the daemon could not keep the Live Activity token".into()))
                    }
                }
            }
        }
        ClientMsg::PushTest { req, event } => match crate::push::Event::parse(&event) {
            None => Some(failed(
                req,
                format!("{event:?} is not a push event: needs_you, failed or turn_done"),
            )),
            Some(event) => {
                let notice = state.push_test_notice(event);
                let state = state.clone();
                let out = out.clone();
                tokio::spawn(async move {
                    let reply = match state.push_send(&notice).await {
                        Ok(_) => req.map(|req| ServerMsg::Ok { req }),
                        Err(why) => Some(failed(req, why)),
                    };
                    if let Some(reply) = reply {
                        let _ = out.send(reply).await;
                    }
                });
                None
            }
        },
        ClientMsg::PushSend { req, .. } if matches!(caller, Caller::Device(_)) => {
            tracing::warn!(%peer, ?caller, "refused: push send from a remote client");
            Some(failed(req, "a push is sent from the machine wheeld runs on".to_string()))
        }
        ClientMsg::PushSend { req, title, body, pane } => {
            tracing::info!(%peer, ?pane, "push send");
            let notice = state.push_sent_notice(title, body, pane);
            let (state, out) = (state.clone(), out.clone());
            tokio::spawn(async move {
                let reply = match state.push_send(&notice).await {
                    Ok(_) => req.map(|req| ServerMsg::Ok { req }),
                    Err(why) => {
                        tracing::warn!(pane = %notice.pane, %why, "push send failed");
                        Some(failed(req, why))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::Status { req } => Some(state.status(req).await),
        ClientMsg::Hello { req } => Some(ServerMsg::Hello {
            req,
            protocol: wheel_proto::PROTOCOL_VERSION,
            compat: wheel_proto::COMPAT,
            ops: wheel_proto::offered().map(str::to_owned).collect(),
        }),
        ClientMsg::RemoteInfo { req } => req.map(|req| crate::remote::info(state, req)),
        // A coding agent's TUI in a terminal pane has no event stream to attach to: the reply says
        // which agent it is, and `agent send` types into it.
        ClientMsg::AgentAttach { req, agent } => match (req, state.terminal_agent(&agent)) {
            (Some(req), Some(found)) => match found {
                Ok(found) => Some(ServerMsg::AgentInTerminal {
                    req,
                    status: state.term_agent_status(&found.term_id),
                    pane: found.pane,
                    agent: found.harness.name().into(),
                    context: found.context,
                }),
                Err(message) => Some(failed(Some(req), message)),
            },
            (req, _) => match state.resolve_agent(&agent) {
            Ok(found) => {
                let found = found.agent;
                // Keyed apart from terminal ids, which share the map, and by the agent's name,
                // so attaching by pane id and by name is one stream.
                let key = format!("agent:{}", found.name);
                if let Some(old) =
                    forwards.insert(key, forward_agent(found, req, out.clone(), peer))
                {
                    old.abort();
                }
                None
            }
            // A pane names the agent but it has not started (a restore keeps it until the login
            // shell answers): the attach streams once it does.
            Err(message) => match state.named_agent(&agent) {
                Some(name) => {
                    tracing::info!(%peer, agent = %name, "agent attach waits for the agent to start");
                    let task = attach_when_started(state.clone(), name.clone(), req, out.clone(), peer);
                    if let Some(old) = forwards.insert(format!("agent:{name}"), task) {
                        old.abort();
                    }
                    None
                }
                None => Some(failed(req, message)),
            },
            },
        },
        ClientMsg::Usage { req, due_only } => {
            // On a task of its own: a read calls the network.
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let Some(req) = req else { return };
                state.usage_read(!due_only).await;
                let reply = ServerMsg::Usage {
                    req,
                    board: state.usage_board(),
                };
                let _ = out.send(reply).await;
            });
            None
        }
        ClientMsg::TaskOutput { req, agent, task } => {
            // A file read of up to 256 KB: on a blocking thread, never in the connection's loop.
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let read = tokio::task::spawn_blocking(move || state.agent(&agent)?.task_output(&task)).await;
                let reply = match read {
                    Ok(Ok((text, truncated))) => match req {
                        Some(req) => ServerMsg::TaskOutput { req, text, truncated },
                        None => return,
                    },
                    Ok(Err(message)) => failed(req, message),
                    Err(e) => failed(req, format!("task output read stopped: {e}")),
                };
                let _ = out.send(reply).await;
            });
            None
        }
        ClientMsg::TaskStop { req, agent, task } => {
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let stopped = match state.agent(&agent) {
                    Ok(found) => found.stop_task(task).await,
                    Err(e) => Err(e),
                };
                let reply = match stopped {
                    Ok(()) => match req {
                        Some(req) => ServerMsg::Ok { req },
                        None => return,
                    },
                    Err(message) => failed(req, message),
                };
                let _ = out.send(reply).await;
            });
            None
        }
        ClientMsg::AgentDetach { agent } => {
            let agent = match state.resolve_agent(&agent) {
                Ok(found) => found.agent.name.clone(),
                Err(_) => state.named_agent(&agent).unwrap_or(agent),
            };
            if let Some(task) = forwards.remove(&format!("agent:{agent}")) {
                task.abort();
                tracing::info!(%peer, %agent, "agent detach");
            }
            None
        }
        ClientMsg::Notify {
            req,
            id,
            level,
            text,
            pane,
            buttons,
        } => {
            if let Some(why) = wheel_proto::ToastButton::refusal(&buttons, pane.as_deref()) {
                Some(failed(req, why.into()))
            } else if text.trim().is_empty() || text.len() > 4000 || id.is_empty() || id.len() > 200 {
                Some(failed(
                    req,
                    "notify needs a text of 1 to 4000 bytes and an id of 1 to 200 bytes".into(),
                ))
            } else {
                // Sized, never the text: a notice can quote anything.
                tracing::info!(%peer, %id, ?level, bytes = text.len(), ?pane, "toast sent");
                let _ = state.global.send(ServerMsg::Toast {
                    id,
                    level,
                    text,
                    pane,
                    buttons,
                });
                req.map(|req| ServerMsg::Ok { req })
            }
        }
        ClientMsg::ToastRun { req, label, command, dir, pane } => {
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let answer = match state.toast_run(&label, &command, dir.as_deref(), pane.as_deref()).await {
                    Ok(()) => req.map(|req| ServerMsg::Ok { req }),
                    Err(why) => Some(failed(req, why)),
                };
                if let Some(answer) = answer {
                    let _ = out.send(answer).await;
                }
            });
            None
        }
        ClientMsg::NotifyClear { req, id } => {
            tracing::info!(%peer, %id, "toast cleared");
            let _ = state.global.send(ServerMsg::ToastClear { id });
            req.map(|req| ServerMsg::Ok { req })
        }
        ClientMsg::AgentNoticeDismiss { req, agent } => {
            match state.resolve_agent(&agent).map(|a| a.agent) {
                Ok(found) => {
                    tracing::info!(%peer, agent = %found.name, "agent notice dismissed");
                    found.set_notice(None);
                    req.map(|req| ServerMsg::Ok { req })
                }
                Err(message) => Some(failed(req, message)),
            }
        }
        ClientMsg::AgentSend { req, agent, text } if let Some(found) = state.terminal_agent(&agent) => {
            tracing::info!(%peer, %agent, chars = text.len(), "agent send to a terminal pane");
            // On a task of its own: the submit key waits for the TUI to read the paste.
            let (state, out) = (state.clone(), out.clone());
            let by_child = matches!(caller, Caller::Child(_));
            tokio::spawn(async move {
                let sent = match found {
                    Ok(found) => state
                        .term_agent_send(&found, &text, by_child)
                        .await
                        .map(|queued| (found.pane, found.harness.name().to_string(), queued)),
                    Err(message) => Err(message),
                };
                let reply = match sent {
                    Ok((pane, agent, queued)) => req.map(|req| ServerMsg::AgentTyped { req, pane, agent, queued }),
                    Err(message) => Some(failed(req, message)),
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::AgentSendHeld { req, agent, text } => {
            tracing::info!(%peer, %agent, chars = text.len(), "agent send to a terminal pane, held for a draft");
            let (state, out) = (state.clone(), out.clone());
            let by_child = matches!(caller, Caller::Child(_));
            let mut stopping = state.stopping.subscribe();
            tokio::spawn(async move {
                let gone = async {
                    tokio::select! {
                        () = out.closed() => {}
                        _ = stopping.recv() => {}
                    }
                };
                let reply = match state.term_agent_send_held(&agent, &text, by_child, gone).await {
                    Ok(Some((found, queued))) => {
                        req.map(|req| ServerMsg::AgentTyped { req, pane: found.pane, agent: found.harness.name().to_string(), queued })
                    }
                    Ok(None) => None,
                    Err(message) => Some(failed(req, message)),
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::AgentSend { req, agent, text } => {
            // Sized, never the text: a prompt can quote anything.
            tracing::info!(%peer, %agent, chars = text.len(), "agent send");
            // Claude Code takes `/clear` itself and starts a new conversation. Codex and pi
            // would read it as a message, so for them it is `agent_conversation_new`, with
            // that op's `conversation` reply.
            let clears = matches!(text.trim(), "/clear" | "/new");
            if clears
                && state
                    .resolve_agent(&agent)
                    .is_ok_and(|a| a.agent.harness() != crate::resume::Harness::Claude)
            {
                spawn_switch(state, out, req, agent, SwitchTo::New, peer);
                return None;
            }
            match state.resolve_agent(&agent).and_then(|a| {
                let name = a.agent.name.clone();
                let turn = a.agent.send(text)?;
                Ok((name, turn))
            }) {
                Ok((agent, turn)) => {
                    req.map(|req| ServerMsg::AgentQueued { req, agent, turn })
                }
                Err(message) => Some(failed(req, message)),
            }
        }
        ClientMsg::AgentCard { req, agent, pane, artifact } => match state.agent_card(&agent, pane, artifact) {
            Ok((agent, card)) => {
                tracing::info!(%peer, %agent, card = %serde_json::to_string(&card).unwrap_or_default(), "agent card");
                req.map(|req| ServerMsg::Ok { req })
            }
            Err(message) => {
                tracing::warn!(%peer, %agent, %message, "agent card refused");
                Some(failed(req, message))
            }
        },
        ClientMsg::AgentSteps { req, agent, change } => {
            let what = change.as_ref().map(|c| match c {
                wheel_proto::StepsChange::Set { .. } => "set",
                wheel_proto::StepsChange::Next => "next",
                wheel_proto::StepsChange::Done => "done",
                wheel_proto::StepsChange::Clear => "clear",
            });
            match state.agent_steps(&agent, change) {
                Ok((agent, entries)) => {
                    if let Some(change) = what {
                        let done = entries.iter().filter(|e| e.status == "completed").count();
                        tracing::info!(%peer, %agent, change, done, total = entries.len(), "agent steps");
                    }
                    req.map(|req| ServerMsg::AgentSteps { req, agent, entries })
                }
                Err(message) => {
                    tracing::warn!(%peer, %agent, change = what, %message, "agent steps refused");
                    Some(failed(req, message))
                }
            }
        }
        ClientMsg::AgentWait {
            req,
            agent,
            timeout_secs,
        } => {
            // On a task of its own, so this connection keeps reading while it waits.
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let result = if !(0.0..=3600.0).contains(&timeout_secs) {
                    Err(format!("timeout_secs is {timeout_secs}; use 0 to 3600"))
                } else if let Some(found) = state.terminal_agent(&agent) {
                    match found {
                        Ok(found) => state
                            .term_agent_wait(&found, std::time::Duration::from_secs_f64(timeout_secs))
                            .await
                            .map(|(status, ready)| crate::agents::AgentWaited {
                                agent: found.harness.name().into(),
                                state: match status {
                                    wheel_proto::ReportedStatus::Idle => wheel_proto::AgentState::Ready,
                                    _ => wheel_proto::AgentState::Busy { queued: 0 },
                                },
                                pane: found.pane,
                                ready,
                            }),
                        Err(message) => Err(message),
                    }
                } else {
                    state
                        .agent_wait(&agent, std::time::Duration::from_secs_f64(timeout_secs))
                        .await
                };
                // The turn's end reaches the status pass through an event; run it before the reply,
                // so whoever reads the layout next sees the turn finished.
                state.refresh_statuses();
                let reply = match result {
                    Ok(w) => req.map(|req| ServerMsg::AgentWaited {
                        req,
                        agent: w.agent,
                        pane: (!w.pane.is_empty()).then_some(w.pane),
                        state: w.state,
                        ready: w.ready,
                    }),
                    Err(message) => Some(failed(req, message)),
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::StorePut { req, plugin, scope, scope_id, key, value, secret, delete_after_secs } => {
            let hub = state.backends.hub.clone();
            spawn_store(state, out, req, peer, move |store| {
                let slot = crate::store::Slot::new(&plugin, scope, scope_id.as_deref())?;
                store.put(&slot, &key, &value, secret, delete_after_secs)?;
                crate::store_feed::refresh(&hub, store, &slot);
                Ok(Box::new(|req| ServerMsg::Ok { req }))
            });
            None
        }
        ClientMsg::StoreGet { req, plugin, scope, scope_id, key } => {
            spawn_store(state, out, req, peer, move |store| {
                let slot = crate::store::Slot::new(&plugin, scope, scope_id.as_deref())?;
                let entry = store.get(&slot, &key)?.map(crate::store::withhold_secret);
                Ok(Box::new(move |req| ServerMsg::StoreValue { req, entry }))
            });
            None
        }
        ClientMsg::StoreList { req, plugin, scope, scope_id, prefix, limit, cursor } => {
            spawn_store(state, out, req, peer, move |store| {
                let slot = crate::store::Slot::new(&plugin, scope, scope_id.as_deref())?;
                let (entries, cursor) = store.list(&slot, &prefix, limit, cursor.as_deref())?;
                let entries = entries.into_iter().map(crate::store::withhold_secret).collect();
                Ok(Box::new(move |req| ServerMsg::StoreValues { req, entries, cursor }))
            });
            None
        }
        ClientMsg::StoreDelete { req, plugin, scope, scope_id, key } => {
            let hub = state.backends.hub.clone();
            spawn_store(state, out, req, peer, move |store| {
                let slot = crate::store::Slot::new(&plugin, scope, scope_id.as_deref())?;
                let deleted = store.delete(&slot, &key)?;
                crate::store_feed::refresh(&hub, store, &slot);
                Ok(Box::new(move |req| ServerMsg::StoreDeleted { req, deleted }))
            });
            None
        }
        ClientMsg::StoreUsage { req, plugin } => {
            spawn_store(state, out, req, peer, move |store| {
                let rows = store.usage(plugin.as_deref())?;
                Ok(Box::new(move |req| ServerMsg::StoreUsage { req, rows }))
            });
            None
        }
        ClientMsg::LeaseClaim { req, key, token } => match state.lease_claim(&key, peer, token) {
            Ok(owner) => {
                tracing::info!(%peer, key, "lease claim");
                req.map(|req| ServerMsg::LeaseClaimed { req, key, owner })
            }
            Err(message) => Some(failed(req, message)),
        },
        ClientMsg::LeaseReclaim { req, key, token } => match state.lease_reclaim(&key, &token, peer) {
            Ok(owner) => {
                tracing::info!(%peer, key, "lease reclaim");
                req.map(|req| ServerMsg::LeaseClaimed { req, key, owner })
            }
            Err(message) => Some(failed(req, message)),
        },
        ClientMsg::LeaseRelease { req, key } => match state.lease_release(&key, peer) {
            Ok(()) => {
                tracing::info!(%peer, key, "lease release");
                req.map(|req| ServerMsg::Ok { req })
            }
            Err(message) => Some(failed(req, message)),
        },
        ClientMsg::AgentVoiceHeard { req, agent, heard } => match state.voice_heard(&agent, heard, peer) {
            Ok(()) => req.map(|req| ServerMsg::Ok { req }),
            Err(message) => Some(failed(req, message)),
        },
        ClientMsg::AgentVoice { req, agent } => {
            // On a task of its own: a voice agent can take seconds to be ready. Numbered here, so
            // calls are ordered as they arrived.
            let call = state.voice_call(peer);
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let reply = match state.agent_voice(call, agent.as_deref(), peer, &out).await {
                    Ok(()) => req.map(|req| ServerMsg::Ok { req }),
                    Err(message) => Some(failed(req, message)),
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::AgentCancel { req, agent } => {
            match state
                .resolve_agent(&agent)
                .and_then(|a| a.agent.cancel())
            {
                Ok(_) => req.map(|req| ServerMsg::Ok { req }),
                Err(message) => Some(failed(req, message)),
            }
        }
        ClientMsg::AgentUnsend { req, agent, turn } => {
            match state
                .resolve_agent(&agent)
                .and_then(|a| a.agent.unsend(turn))
            {
                Ok(text) => {
                    tracing::info!(%peer, %agent, turn, chars = text.len(), "agent unsend");
                    req.map(|req| ServerMsg::Ok { req })
                }
                Err(message) => {
                    tracing::warn!(%peer, %agent, turn, %message, "agent unsend failed");
                    Some(failed(req, message))
                }
            }
        }
        ClientMsg::AgentSendNow { req, agent, turn } => {
            match state
                .resolve_agent(&agent)
                .and_then(|a| a.agent.send_now(turn))
            {
                Ok(()) => {
                    tracing::info!(%peer, %agent, turn, "agent send now");
                    req.map(|req| ServerMsg::Ok { req })
                }
                Err(message) => {
                    tracing::warn!(%peer, %agent, turn, %message, "agent send now failed");
                    Some(failed(req, message))
                }
            }
        }
        ClientMsg::AgentClearQueue { req, agent } => {
            match state
                .resolve_agent(&agent)
                .and_then(|a| a.agent.clear_queue())
            {
                Ok(cleared) => {
                    tracing::info!(%peer, %agent, cleared, "agent clear queue");
                    req.map(|req| ServerMsg::Ok { req })
                }
                Err(message) => {
                    tracing::warn!(%peer, %agent, %message, "agent clear queue failed");
                    Some(failed(req, message))
                }
            }
        }
        ClientMsg::AgentConfigSet {
            req,
            agent,
            config,
            value,
        } => {
            let result = match state.resolve_agent(&agent).map(|a| a.agent) {
                Ok(found) => found.set_config(config.clone(), value.clone()).await,
                Err(message) => Err(message),
            };
            match result {
                Ok(()) => {
                    tracing::info!(%peer, %agent, %config, %value, "agent config set");
                    // The mode is saved with the pane, so a restart keeps it.
                    state.save_layout_soon();
                    req.map(|req| ServerMsg::Ok { req })
                }
                Err(message) => {
                    tracing::warn!(%peer, %agent, %config, %value, %message, "agent config set failed");
                    Some(failed(req, message))
                }
            }
        }
        // On tasks of their own, never inline: each waits on the agent, which takes up to a minute
        // to load a conversation, and this connection has to keep reading frames meanwhile.
        ClientMsg::AgentConversationLs { req, agent, limit, before, before_id } => {
            let (state, out) = (state.clone(), out.clone());
            tokio::spawn(async move {
                let listed = match state.resolve_agent(&agent) {
                    Ok(found) => found.agent.conversations(limit.map(|n| n as usize), before.map(|at| (at, before_id))).await,
                    Err(message) => Err(message),
                };
                let reply = match listed {
                    Ok((conversations, more)) => req.map(|req| ServerMsg::Conversations {
                        req,
                        agent,
                        conversations,
                        more,
                    }),
                    Err(message) => {
                        tracing::warn!(%peer, %message, "agent conversation ls failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::AgentConversationHistory { req, agent, id } => {
            let (state, out) = (state.clone(), out.clone());
            tokio::spawn(async move {
                let read = match state.resolve_agent(&agent) {
                    Ok(found) => found.agent.conversation_history(&id).await,
                    Err(message) => Err(message),
                };
                let reply = match read {
                    Ok(events) => req.map(|req| ServerMsg::ConversationHistory {
                        req,
                        agent,
                        id,
                        found: events.is_some(),
                        events: events.unwrap_or_default(),
                    }),
                    Err(message) => {
                        tracing::warn!(%peer, %message, "agent conversation history failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::AgentConversationNew { req, agent } => {
            spawn_switch(state, out, req, agent, SwitchTo::New, peer);
            None
        }
        // On a task of its own, like `pane_start`: the fork's agent takes a while to come up.
        ClientMsg::AgentFork { req, agent, turns } => {
            let (state, out) = (state.clone(), out.clone());
            tokio::spawn(async move {
                let reply = match (req, state.pane_fork(&agent, turns as usize).await) {
                    (Some(req), Ok(s)) => Some(ServerMsg::Started {
                        req,
                        pane: s.pane,
                        agent: s.agent,
                        state: s.state,
                    }),
                    (_, Ok(_)) => None,
                    (req, Err(message)) => {
                        tracing::warn!(%peer, %agent, turns, %message, "agent fork failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::AgentConversationResume { req, agent, id } => {
            spawn_switch(state, out, req, agent, SwitchTo::Resume(id), peer);
            None
        }
        ClientMsg::AgentRewind { req, agent, turns } => {
            spawn_switch(state, out, req, agent, SwitchTo::Rewind(turns as usize), peer);
            None
        }
        ClientMsg::PermAnswer { req, id, choice } => {
            match state.perms.answer(&id, &choice, &peer.to_string()) {
                Ok(_) => req.map(|req| ServerMsg::Ok { req }),
                Err(message) => Some(failed(req, message)),
            }
        }
        ClientMsg::TermOpen {
            req,
            cwd,
            cols,
            rows,
        } => {
            let cwd = cwd.unwrap_or_else(|| std::env::var("HOME").unwrap_or_else(|_| "/".into()));
            match state
                .open_term(cwd, None, (cols, rows), Owner::Client, None, &BTreeMap::new(), None)
                .await
            {
                Ok(term) => Some(ServerMsg::TermOpened {
                    req,
                    id: term.id.clone(),
                    pid: term.pid,
                }),
                Err(message) => Some(failed(req, message)),
            }
        }
        ClientMsg::SpaceCreate {
            req,
            cwd,
            name,
            focus,
            pane,
            session,
        } => {
            let dir = cwd.clone().unwrap_or_else(crate::spaces::home_dir);
            state.read_title_buttons_ahead(&dir).await;
            let made = state.space_create(cwd, name, pane.as_deref(), session.as_deref()).map(|s| s.id);
            state.forget_title_buttons_ahead(&dir);
            if let (true, Ok(id)) = (focus, &made) {
                let _ = state.focus_requested(Some(id), None);
            }
            created(req, made)
        }
        ClientMsg::SessionNew { req, name, dir } => created(req, state.session_new(&name, dir.as_deref())),
        ClientMsg::PaneRunning { req, panes } => req.map(|req| ServerMsg::PanesRunning { req, running: state.pane_running(&panes) }),
        ClientMsg::SpaceRead { req, space } => done(req, state.space_read(&space)),
        ClientMsg::SpacePush { req, space, on } => done(req, state.space_push(&space, on)),
        ClientMsg::SessionRename { req, session, name } => {
            done(req, state.session_rename(&session, &name))
        }
        ClientMsg::SessionClose { req, session } => done(req, state.session_close(&session)),
        ClientMsg::SessionReorder {
            req,
            session,
            index,
        } => done(req, state.session_reorder(&session, index)),
        ClientMsg::SessionMove {
            req,
            space,
            session,
            index,
        } => done(req, state.session_move(&space, &session, index)),
        ClientMsg::DirRecent { req } => req.map(|req| ServerMsg::DirRecent {
            req,
            dirs: state.recent.lock().unwrap().clone(),
        }),
        ClientMsg::DirList { req, path } => req.map(|req| {
            let (path, dirs, error) = state.dir_list(&path);
            ServerMsg::DirList {
                req,
                path,
                dirs,
                error,
            }
        }),
        ClientMsg::FileWatch { req, path, cwd } => req.map(|req| watches.watch(req, path, cwd, out)),
        ClientMsg::FsList { req, pane, path } => req.map(|req| crate::fs_pane::fs_list(state, req, pane, path)),
        ClientMsg::FsSetRoot { req, pane, path } => done(req, state.fs_set_root(&pane, &path)),
        ClientMsg::FsWatch { req, pane } => done(req, fs_watches.watch(state, &pane, out)),
        ClientMsg::FilePeek {
            req,
            path,
            cwd,
            line,
            context,
        } => req.map(|req| crate::files::file_peek(req, &path, cwd.as_deref(), line, context)),
        ClientMsg::Diagram { req, source, palette, scale } => match req {
            // Laying out measures every label against the system fonts: off the async threads.
            Some(req) => {
                let dir = state.instance_dir.join(DRAWINGS);
                tokio::task::spawn_blocking(move || diagram(req, &source, palette, scale, &dir)).await.ok()
            }
            None => None,
        },
        ClientMsg::SvgImage { req, svg, scale } => match req {
            Some(req) => {
                let dir = state.instance_dir.join(DRAWINGS);
                tokio::task::spawn_blocking(move || svg_image(req, &svg, scale, &dir)).await.ok()
            }
            None => None,
        },
        ClientMsg::PaneOpen {
            req,
            pane,
            files,
            reuse,
            dir,
            url,
            home,
            artifact,
            scope,
            focus,
            site,
        } => {
            let mut file = None;
            let opened = match files {
                Some(wheel_proto::FilesPath::File(path)) if reuse && url.is_none() && home.is_none() && artifact.is_none() && scope.is_none() => {
                    state.pane_open_file_link(&pane, dir, site, &path).await.map(|(new, shown)| {
                        file = shown;
                        new
                    })
                }
                files => state.pane_open(&pane, dir, site, home.or(url), artifact, scope, files).await,
            };
            if let (true, Ok(new)) = (focus, &opened) {
                state.show_pane(new);
            }
            match created(req, opened) {
                Some(ServerMsg::Created { req, id, placed_by, .. }) => Some(ServerMsg::Created { req, id, placed_by, file }),
                other => other,
            }
        }
        ClientMsg::PaneRun {
            req,
            pane,
            command,
            focus,
            site,
            exec,
        } => {
            let ran = state.pane_run(&pane, &command, site, exec).await;
            if let (true, Ok(new)) = (focus, &ran) {
                state.show_pane(new);
            }
            created(req, ran)
        }
        ClientMsg::PaneExit { req, pane, wait_ms } => {
            let exit = state.pane_exit(&pane, wait_ms.map(std::time::Duration::from_millis)).await;
            match (req, exit) {
                (Some(req), Ok(exit)) => Some(ServerMsg::PaneExit { req, pane, exit }),
                (req, Err(e)) => Some(failed(req, e)),
                (None, Ok(_)) => None,
            }
        }
        ClientMsg::AgentHomes { req, agent, path } => req.map(|req| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
            let found =
                crate::homes::agent_homes(&agent, path.as_deref(), std::path::Path::new(&home));
            tracing::info!(%agent, ?path, found = found.as_ref().map(|f| f.0.len()), "agent_homes");
            match found {
                Some((homes, checked)) => ServerMsg::AgentHomes {
                    req,
                    homes,
                    checked,
                    error: None,
                },
                None => ServerMsg::AgentHomes {
                    req,
                    homes: Vec::new(),
                    checked: None,
                    error: Some(format!("{agent:?} is not an agent wheel runs")),
                },
            }
        }),
        ClientMsg::DirRoots { req } => req.map(|req| ServerMsg::DirRoots {
            req,
            roots: state.dir_roots(),
        }),
        ClientMsg::SpaceRename { req, space, name } => done(req, state.space_rename(&space, &name)),
        ClientMsg::PanePin { req, pane, on } => done(req, state.pane_pin(&pane, on)),
        ClientMsg::PaneRename { req, pane, name } => done(req, state.pane_rename(&pane, &name)),
        ClientMsg::PanePush { req, pane, on } => done(req, state.pane_push(&pane, on)),
        ClientMsg::SpaceClose { req, id, if_empty } => done(req, state.space_close(&id, if_empty)),
        ClientMsg::Focus { req, space, pane } => done(
            req,
            state.focus_requested(space.as_deref(), pane.as_deref()),
        ),
        ClientMsg::PaneSplit {
            req,
            pane,
            dir,
            focus,
            site,
        } => match state.pane_split(&pane, dir, site) {
            Ok((id, strategy)) => {
                if focus {
                    state.show_pane(&id);
                }
                req.map(|req| ServerMsg::Created {
                    req,
                    id,
                    placed_by: strategy.map(|s| s.name().to_string()),
                    file: None,
                })
            }
            Err(message) => Some(failed(req, message)),
        },
        ClientMsg::PaneSetSite { req, pane, site } => done(req, state.pane_set_site(&pane, site)),
        ClientMsg::PaneSetFrame { req, pane, frame } => done(req, state.pane_set_frame(&pane, frame)),
        ClientMsg::PaneSwap { req, pane, with } => done(req, state.pane_swap(&pane, &with)),
        ClientMsg::PaneMove { req, pane, to } => {
            let focus = matches!(&to, wheel_proto::MoveTarget::NewSpace { focus: true, .. });
            let moved = state.pane_move(&pane, to);
            if focus && moved.is_ok() {
                state.show_pane(&pane);
            }
            done(req, moved)
        }
        ClientMsg::PaneClose { req, pane, force } => done(req, state.pane_close_held(&pane, force)),
        ClientMsg::PanesDirty { req, panes } => {
            dirty.set(panes);
            done(req, Ok(()))
        }
        ClientMsg::PaneMirror { req, source, space } => created(req, state.pane_mirror(&source, &space)),
        ClientMsg::PaneSetKind {
            req,
            pane,
            kind,
            artifact,
            scope,
            url,
            home,
            plugin,
            files,
        } => {
            // The page and the home reach `pane_set_kind` as one: the home, else the page.
            if home.is_some() && kind != wheel_proto::NewPaneKind::Browser {
                return Some(failed(req, format!("home is only for a browser pane, not {kind:?}").to_lowercase()));
            }
            if kind == wheel_proto::NewPaneKind::Files {
                if artifact.is_some() || scope.is_some() || url.is_some() || plugin.is_some() {
                    return Some(failed(req, "a files pane takes files only".into()));
                }
                let Some(files) = files else {
                    return Some(failed(req, "a files pane needs files, a dir or a file".into()));
                };
                return done(req, state.pane_set_files(&pane, &files).map(|_| ()));
            }
            if files.is_some() {
                return Some(failed(req, format!("files is only for a files pane, not {kind:?}").to_lowercase()));
            }
            let set = state
                .pane_set_kind(&pane, kind, artifact, scope, home.or(url), plugin)
                .await
                .map(|_| ());
            done(req, set)
        }
        // On a task of its own, never inline: an agent takes up to a minute to come up, and this
        // connection has to keep reading frames meanwhile — terminal input, agent attaches and
        // permission answers are on the same socket.
        ClientMsg::PaneStart {
            req,
            pane,
            kind,
            message,
            agent,
            model,
            permission_mode,
            sandbox,
            dir,
        } => {
            let (state, out) = (state.clone(), out.clone());
            tokio::spawn(async move {
                let started = match state.space_holding(&pane) {
                    Ok(space) => {
                        state
                            .pane_start(
                                &space,
                                Some(pane),
                                kind,
                                StartOptions {
                                    message,
                                    agent,
                                    model,
                                    permissions: AgentPermissions {
                                        permission_mode,
                                        sandbox,
                                        approvals_reviewer: None,
                                        permission_profile: None,
                                    },
                                    dir,
                                },
                            )
                            .await
                    }
                    Err(e) => Err(e),
                };
                let reply = match (req, started) {
                    (Some(req), Ok(s)) => Some(ServerMsg::Started {
                        req,
                        pane: s.pane,
                        agent: s.agent,
                        state: s.state,
                    }),
                    (_, Ok(_)) => None,
                    (req, Err(message)) => {
                        tracing::warn!(%peer, %message, "pane start failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        // On a task of its own: a switch waits for the other view's process to stop.
        ClientMsg::PaneReload { req, pane, set, unset } => {
            let (state, out) = (state.clone(), out.clone());
            tokio::spawn(async move {
                let reply = match state.pane_reload(&pane, set, unset).await {
                    Ok(crate::reload::Reloaded::Done) => req.map(|req| ServerMsg::Ok { req }),
                    // A busy agent's reload waits in its queue; the reply names its turn, as a
                    // queued message's does.
                    Ok(crate::reload::Reloaded::Queued { agent, turn }) => {
                        req.map(|req| ServerMsg::AgentQueued { req, agent, turn })
                    }
                    Err(message) => {
                        tracing::warn!(%peer, %pane, %message, "pane reload failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::PaneView { req, pane, to } => {
            let (state, out) = (state.clone(), out.clone());
            tokio::spawn(async move {
                let reply = match (req, state.pane_view(&pane, to).await) {
                    (Some(req), Ok((view, conversation, switch_ms))) => Some(ServerMsg::PaneView {
                        req,
                        pane,
                        view,
                        conversation,
                        switch_ms,
                    }),
                    (_, Ok(_)) => None,
                    (req, Err(message)) => {
                        tracing::warn!(%peer, %pane, ?to, %message, "pane view switch failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::PaneInfo { req, pane } => {
            let (state, out) = (state.clone(), out.clone());
            tokio::spawn(async move {
                let reply = match (req, state.pane_info(&pane).await) {
                    (Some(req), Ok((pane, kind, fields, login, reference))) => Some(ServerMsg::PaneInfo {
                        req,
                        pane,
                        kind,
                        fields,
                        login,
                        reference,
                    }),
                    (_, Ok(_)) => None,
                    (req, Err(message)) => {
                        tracing::warn!(%peer, %pane, %message, "pane info failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::SpaceProcs { req, space } => {
            let (state, out) = (state.clone(), out.clone());
            tokio::spawn(async move {
                let reply = match (req, state.space_procs(&space).await) {
                    (Some(req), Ok(procs)) => Some(ServerMsg::Procs { req, space, procs }),
                    (_, Ok(_)) => None,
                    (req, Err(message)) => {
                        tracing::warn!(%peer, %space, %message, "space procs failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::ProcsWatch { req, space } => {
            state.watch_procs(out, space);
            req.map(|req| ServerMsg::Ok { req })
        }
        ClientMsg::ProcStop {
            req,
            space,
            pid,
            force,
        } => {
            let (state, out) = (state.clone(), out.clone());
            tokio::spawn(async move {
                let reply = match (req, state.proc_stop(&space, pid, force).await) {
                    (Some(req), Ok(())) => Some(ServerMsg::Ok { req }),
                    (_, Ok(())) => None,
                    (req, Err(message)) => {
                        tracing::warn!(%peer, %space, pid, %message, "process stop failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::PaneReport {
            req,
            pane,
            status,
            reason,
        } => match state.pane_report(&pane, status, reason) {
            Ok(()) => req.map(|req| ServerMsg::Ok { req }),
            Err(message) => {
                tracing::warn!(%peer, %pane, %message, "pane report failed");
                Some(failed(req, message))
            }
        },
        ClientMsg::PaneReportConversation {
            req,
            pane,
            conversation,
            pid,
        } => match state.pane_report_conversation(&pane, &conversation, pid) {
            Ok(()) => req.map(|req| ServerMsg::Ok { req }),
            Err(message) => {
                tracing::warn!(%peer, %pane, %message, "pane conversation report failed");
                Some(failed(req, message))
            }
        },
        ClientMsg::WorkSet {
            req,
            pane,
            items,
            stage,
            note,
        } => match state.work_set(&pane, items, stage, note) {
            Ok(()) => req.map(|req| ServerMsg::Ok { req }),
            Err(message) => {
                tracing::warn!(%peer, %pane, %message, "work set failed");
                Some(failed(req, message))
            }
        },
        ClientMsg::PaneReportContext { req, pane, context } => {
            match state.pane_report_context(&pane, context) {
                Ok(()) => req.map(|req| ServerMsg::Ok { req }),
                Err(message) => {
                    tracing::warn!(%peer, %pane, %message, "pane context report failed");
                    Some(failed(req, message))
                }
            }
        }
        ClientMsg::PaneConsole {
            req,
            pane,
            reset,
            entries,
        } => {
            // Whose copy of the page wrote it is the connection's to say, never the message's: the
            // kind its render offer named.
            let side = state.renderers.side_of(peer).ok_or_else(|| {
                "a console report comes from a client that offered to render (render_offer)".to_string()
            });
            match side.and_then(|side| state.pane_console(&pane, side, reset, entries)) {
                Ok(()) => req.map(|req| ServerMsg::Ok { req }),
                Err(message) => {
                    tracing::warn!(%peer, %pane, %message, "pane console report failed");
                    Some(failed(req, message))
                }
            }
        }
        ClientMsg::PaneConsoleRead {
            req,
            pane,
            since,
            on,
        } => {
            match Side::parse(on.as_deref()).and_then(|side| state.pane_console_read(&pane, side, since)) {
                Ok(entries) => req.map(|req| ServerMsg::Console { req, pane, entries }),
                Err(message) => {
                    tracing::warn!(%peer, %pane, %message, "pane console read failed");
                    Some(failed(req, message))
                }
            }
        }
        ClientMsg::PaneHome { req, pane, url } => {
            // Which client asked is the connection's to say: a paired device's name, the Mac app,
            // or `local` for the `wheel` command and agents.
            let by = state.client_name(peer, caller);
            match state.pane_home(&pane, url.as_deref(), &by) {
                Ok(url) => req.map(|req| ServerMsg::PaneHome { req, pane, url }),
                Err(message) => {
                    tracing::warn!(%peer, %pane, client = %by, %message, "pane home failed");
                    Some(failed(req, message))
                }
            }
        }
        ClientMsg::PaneBrowserOpen {
            req,
            pane,
            text,
            on,
        } => {
            let side = match on.as_deref().map(|on| crate::render::Side::parse(Some(on))).transpose() {
                Ok(side) => side,
                Err(message) => return Some(failed(req, message)),
            };
            let url = match state.pane_browser_open(&pane, &text) {
                Ok(url) => url,
                Err(message) => {
                    tracing::warn!(%peer, %pane, %message, "pane browser open failed");
                    return Some(failed(req, message));
                }
            };
            let Some(side) = side else {
                return req.map(|req| ServerMsg::Opened { req, pane, url });
            };
            // Asking that browser to go takes as long as the client takes to answer.
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let moved = state
                    .pane_inspect(&pane, "open", Some(url.clone()), None, side)
                    .await
                    .map(|_| ());
                let reply = match moved {
                    Ok(()) => req.map(|req| ServerMsg::Opened { req, pane, url }),
                    Err(message) => {
                        tracing::warn!(%peer, %pane, on = side.as_str(), %message, "pane browser open failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::View {
            req,
            window,
            session,
            space,
            pane,
        } => {
            // A client that does not name the session gets the one holding its space.
            let session = session.or_else(|| space.as_deref().and_then(|s| state.session_id_holding(s)));
            let view = wheel_proto::WindowView {
                window,
                session,
                space,
                pane,
            };
            // Stored as reported: a view can name a space or pane that closed a moment ago, and
            // `client_ls` leaves out what no longer exists.
            tracing::debug!(%peer, window = %view.window, space = ?view.space, pane = ?view.pane, "view");
            let changed = state
                .views
                .report(peer, state.client_name(peer, caller), view);
            state.panes_shown(&changed);
            state.title_wake.notify_one();
            done(req, Ok(()))
        }
        ClientMsg::ClientLs { req } => req.map(|req| ServerMsg::Clients {
            req,
            clients: state.client_list(),
        }),
        ClientMsg::WindowOffer {} => {
            state.mac_apps.offer(peer, out.clone());
            None
        }
        ClientMsg::WindowAnswer { id, data, error } => {
            let answer = match error {
                Some(message) => Err(message),
                None => Ok(data.unwrap_or(serde_json::Value::Null)),
            };
            state.mac_apps.answer(peer, id, answer);
            None
        }
        ClientMsg::Window { req, command } => {
            // On a task of its own: the Mac app answers when it has done it.
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let reply = match state.window_command(command).await {
                    Ok(data) => req.map(|req| ServerMsg::WindowReply { req, data }),
                    Err(message) => Some(failed(req, message)),
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::RenderOffer { kind } => {
            // What the client is comes from the offer: a Mac attached remotely is a paired device too.
            let side = Side::of(kind);
            let (device, name) = match caller {
                Caller::Device(id) => (Some(id.clone()), state.devices.name(id).unwrap_or_else(|| id.clone())),
                Caller::Local | Caller::Child(_) => (None, side.as_str().to_string()),
            };
            state.renderers.offer(peer, out.clone(), device, side, name);
            None
        }
        offer @ (ClientMsg::FeedOffer {} | ClientMsg::FeedOfferPhone {}) => {
            let device = match caller {
                Caller::Device(id) => Some(id.clone()),
                Caller::Local | Caller::Child(_) => None,
            };
            let side = match offer {
                ClientMsg::FeedOfferPhone {} => crate::render::Side::Phone,
                _ => crate::render::Side::Mac,
            };
            state.feeds.offer(side, peer, out.clone(), device);
            None
        }
        ClientMsg::FeedEnded { id, message } => {
            state.feeds.ended(peer, id, &message);
            None
        }
        ClientMsg::FeedInputDone { id, input, error } => {
            state.feeds.input_done(peer, id, input, error);
            None
        }
        ClientMsg::Inspected { id, text } => {
            tracing::info!(%peer, id, chars = text.len(), "inspected");
            state.renderers.answer(peer, id, Ok(text.into_bytes()));
            None
        }
        ClientMsg::PaneInspect {
            req,
            pane,
            action,
            arg,
            path,
            on,
        } => {
            // On a task of its own: a client takes as long as it takes to answer.
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let side = match crate::render::Side::parse(on.as_deref()) {
                    Ok(side) => side,
                    Err(message) => {
                        let _ = out.send(failed(req, message)).await;
                        return;
                    }
                };
                if action == "record" || action == "record-composite" {
                    let composite = action == "record-composite";
                    let reply = match record_request(&state, &pane, arg, path.clone(), side, composite).await {
                        Ok((recorded_path, rec)) => req.map(|req| ServerMsg::PaneRecorded {
                            req,
                            pane,
                            path: recorded_path,
                            bytes: rec.bytes,
                            frames: rec.frames,
                            millis: rec.millis,
                        }),
                        Err(message) => {
                            tracing::warn!(%peer, %pane, %message, "pane record failed");
                            Some(failed(req, message))
                        }
                    };
                    if let Some(reply) = reply {
                        let _ = out.send(reply).await;
                    }
                    return;
                }
                let reply = match state.pane_inspect(&pane, &action, arg, path.clone(), side).await {
                    Ok(crate::render::InspectOutcome::Text(text)) => {
                        req.map(|req| ServerMsg::Inspected { req, pane, text })
                    }
                    Ok(crate::render::InspectOutcome::Shot(bytes)) => {
                        req.map(|req| ServerMsg::PaneShot {
                            req,
                            pane,
                            path: path.unwrap_or_default(),
                            bytes,
                        })
                    }
                    Err(message) => {
                        tracing::warn!(%peer, %pane, %action, %message, "pane inspect failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::RenderRefused { id, message } => {
            tracing::info!(%peer, id, %message, "render refused by client");
            state.renderers.answer(peer, id, Err(message));
            None
        }
        ClientMsg::PaneShot {
            req,
            pane,
            path,
            on,
            full,
        } => {
            // On a task of its own: a client takes as long as it takes to draw.
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let side = match crate::render::Side::parse(on.as_deref()) {
                    Ok(side) => side,
                    Err(message) => {
                        let _ = out.send(failed(req, message)).await;
                        return;
                    }
                };
                let reply = match state.pane_shot(&pane, &path, side, full).await {
                    Ok(bytes) => req.map(|req| ServerMsg::PaneShot {
                        req,
                        pane,
                        path,
                        bytes,
                    }),
                    Err(message) => {
                        tracing::warn!(%peer, %pane, %message, "pane shot failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::PaneRender { req, pane, width, height, scale, profile, wait } => {
            // On a task of its own: a render waits on the render thread for up to its timeout.
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let reply = match state.pane_render(&pane, profile.as_deref(), width, height, scale, wait).await {
                    Ok(rendered) => req.map(|req| rendered.reply(req, pane)),
                    Err(message) => {
                        tracing::warn!(%peer, %pane, %message, "pane render failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::PaneData { req, pane } => {
            // On a task of its own: a backend can take seconds to start and to answer.
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let reply = match state.pane_data(&pane).await {
                    Ok(data) => req.map(|req| ServerMsg::PaneData { req, data }),
                    Err(message) => {
                        tracing::warn!(%peer, %pane, %message, "pane data failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::SpaceEqualize { req, space } => done(req, state.space_equalize(&space)),
        // Spawned: an agent pane moved to a folder waits for its new agent.
        ClientMsg::PaneSetDir { req, pane, dir } => {
            let (state, out) = (state.clone(), out.clone());
            tokio::spawn(async move {
                if let Some(reply) = done(req, state.pane_set_dir(&pane, &dir).await) {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::PaneChangeDir { req, pane, dir, force } => {
            let (state, out) = (state.clone(), out.clone());
            let by_child = matches!(caller, Caller::Child(_));
            tokio::spawn(async move {
                if let Some(reply) = done(req, state.pane_change_dir(&pane, &dir, force, by_child).await) {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::SplitRatio { req, split, ratio } => done(req, state.split_ratio(&split, ratio)),
        ClientMsg::ArtifactNew {
            req,
            name,
            scope,
            space,
            pane,
            path,
            ends_with_pane,
            expires_in,
            renderer,
            files,
            reply_to,
            webhook,
            description,
            url,
            by,
        } => {
            let made = state.artifact_new(
                &name,
                scope,
                crate::artifacts::Place { space: space.as_deref(), pane: pane.as_deref(), ..Default::default() },
                path.as_deref(),
                (ends_with_pane.as_deref(), expires_in),
                crate::artifacts::Post {
                    renderer: renderer.as_deref(),
                    files: &files,
                    reply_to: reply_to.as_deref(),
                    webhook: webhook.as_deref(),
                    description: description.as_deref(),
                    url: url.as_deref(),
                },
            );
            if let (Ok(info), Some(pane), Ok(cwd)) = (&made, &by, state.artifact_space(crate::artifacts::Place { space: space.as_deref(), pane: pane.as_deref(), ..Default::default() })) {
                state.artifact_made_by(pane, info.scope, &cwd, &info.name);
            }
            one_artifact(req, made, "artifact new")
        }
        ClientMsg::ArtifactAdd {
            req,
            path,
            name,
            scope,
            space,
            pane,
            title,
            description,
            command,
            every,
        } => one_artifact(
            req,
            state.artifact_add(
                &path,
                name.as_deref(),
                scope,
                crate::artifacts::Place { space: space.as_deref(), pane: pane.as_deref(), ..Default::default() },
                crate::artifacts::Declared {
                    title,
                    description,
                    command,
                    every,
                    ..Default::default()
                },
            ),
            "artifact add",
        ),
        ClientMsg::ArtifactRemove {
            req,
            name,
            scope,
            space,
            pane,
        } => one_artifact(
            req,
            state.artifact_remove(&name, scope, crate::artifacts::Place { space: space.as_deref(), pane: pane.as_deref(), ..Default::default() }),
            "artifact remove",
        ),
        ClientMsg::ArtifactPromote {
            req,
            name,
            to,
            scope,
            space,
            pane,
            from,
        } => {
            // Waits on a person, so the connection keeps reading while the request is open. When
            // the connection goes first, dropping the call withdraws the request.
            let (state, out) = (state.clone(), out.clone());
            tokio::spawn(async move {
                let result = tokio::select! {
                    result = state.artifact_promote(&name, to, scope, crate::artifacts::Place { space: space.as_deref(), pane: pane.as_deref(), ..Default::default() }, from.as_deref()) => result,
                    () = out.closed() => return,
                };
                if let Some(reply) = one_artifact(req, result, "artifact promote") {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::PageFiles { req, update } => match state.page_files(update) {
            Ok(files) => req.map(|req| ServerMsg::PageFiles { req, files }),
            Err(message) => {
                tracing::warn!(update, %message, "page files request refused");
                Some(failed(req, message))
            }
        },
        ClientMsg::BuiltinLs { req } => builtins_reply(req, state.builtin_ls(), "builtin ls"),
        ClientMsg::BuiltinInstall { req, name } => {
            builtins_reply(req, state.builtin_install(&name), "builtin install")
        }
        ClientMsg::BuiltinUpdate {
            req,
            name,
            on_edited,
        } => match state.builtin_update(&name, on_edited) {
            Ok(crate::builtins::Updated::Edited(edited)) => {
                req.map(|req| ServerMsg::BuiltinEdited { req, name, edited })
            }
            Ok(crate::builtins::Updated::Done(builtins)) => {
                builtins_reply(req, Ok(builtins), "builtin update")
            }
            Err(message) => builtins_reply(req, Err(message), "builtin update"),
        },
        ClientMsg::BuiltinRemove { req, name } => {
            builtins_reply(req, state.builtin_remove(&name), "builtin remove")
        }
        ClientMsg::ArtifactShow {
            req,
            name,
            scope,
            space,
            pane,
        } => one_artifact(
            req,
            state.artifact_show(&name, scope, crate::artifacts::Place { space: space.as_deref(), pane: pane.as_deref(), ..Default::default() }),
            "artifact show",
        ),
        ClientMsg::BookmarkLs { req, pane } => match state.bookmarks(&pane) {
            Ok(bookmarks) => req.map(|req| ServerMsg::Bookmarks { req, bookmarks }),
            Err(message) => Some(failed(req, message)),
        },
        ClientMsg::TitleButtonLs { req, space, pane } => match state.title_buttons(&space, pane.as_deref()) {
            Ok(buttons) => req.map(|req| ServerMsg::TitleButtons {
                req,
                space,
                buttons,
            }),
            Err(message) => Some(failed(req, message)),
        },
        ClientMsg::TitleButtonPress { req, space, pane, id } => {
            done(req, state.title_button_press(&space, pane.as_deref(), &id))
        }
        ClientMsg::StreamLs { req, space } => match state.stream_ls(space.as_deref()) {
            Ok(groups) => req.map(|req| ServerMsg::Streams { req, groups }),
            Err(message) => Some(failed(req, message)),
        },
        ClientMsg::StreamStart { req, group, space } => {
            match state.stream_start(&group, space.as_deref()).await {
                Ok(stream) => req.map(|req| ServerMsg::StreamStarted { req, stream }),
                Err(message) => Some(failed(req, message)),
            }
        }
        ClientMsg::StreamStop { req, group, space } => {
            done(req, state.stream_stop(&group, space.as_deref()))
        }
        ClientMsg::StreamTail {
            req,
            group,
            space,
            since_ms,
            follow,
        } => match state.stream_find(&group, space.as_deref()) {
            Ok(run) => {
                let since = since_ms.map(|ms| wheel_proto::unix_ms_now().saturating_sub(ms));
                let (lines, rx) = run.tail(since, follow);
                let ended = !follow || rx.is_none();
                let req = req?;
                let key = format!("stream:{req}");
                let first = ServerMsg::StreamLines { req, lines, ended };
                if let Some(mut rx) = rx {
                    let out = out.clone();
                    let group = group.clone();
                    let task = tokio::spawn(async move {
                        if out.send(first).await.is_err() {
                            return;
                        }
                        loop {
                            let (lines, ended) = match rx.recv().await {
                                Ok(crate::streams::Event::Line(line)) => (vec![line], false),
                                Ok(crate::streams::Event::Ended) | Err(broadcast::error::RecvError::Closed) => {
                                    (Vec::new(), true)
                                }
                                Err(broadcast::error::RecvError::Lagged(n)) => {
                                    tracing::warn!(%group, skipped = n, "a following tail fell behind and skipped lines");
                                    let note = wheel_proto::StreamLine {
                                        arrived: wheel_proto::unix_ms_now(),
                                        occurred: None,
                                        source: "wheeld".into(),
                                        text: format!("skipped {n} lines: this tail fell behind"),
                                    };
                                    (vec![note], false)
                                }
                            };
                            if out.send(ServerMsg::StreamLines { req, lines, ended }).await.is_err() || ended {
                                return;
                            }
                        }
                    });
                    if let Some(old) = forwards.insert(key, task) {
                        old.abort();
                    }
                    None
                } else {
                    Some(first)
                }
            }
            Err(message) => Some(failed(req, message)),
        },
        ClientMsg::AgentEventsFollow { req } => {
            let Some(req) = req else {
                return Some(failed(None, "agent_events_follow needs a req to send its events under".into()));
            };
            // Subscribed before the reply, so no event after the `ok` is missed.
            let mut events = state.agent_events.subscribe();
            let out = out.clone();
            let task = tokio::spawn(async move {
                if out.send(ServerMsg::Ok { req }).await.is_err() {
                    return;
                }
                loop {
                    let msg = match events.recv().await {
                        Ok(event) => ServerMsg::AgentEventsLine { req, event: (*event).clone() },
                        Err(broadcast::error::RecvError::Lagged(missed)) => {
                            tracing::warn!(%peer, missed, "an agent event stream fell behind and dropped events");
                            ServerMsg::AgentEventsMissed { req, missed }
                        }
                        Err(broadcast::error::RecvError::Closed) => return,
                    };
                    if out.send(msg).await.is_err() {
                        return;
                    }
                }
            });
            if let Some(old) = forwards.insert(format!("agent-events:{req}"), task) {
                old.abort();
            }
            None
        }
        ClientMsg::SettingsLs { req, space } => {
            settings_reply(req, state.settings_ls(space.as_deref()), "settings ls")
        }
        ClientMsg::SettingSet {
            req,
            key,
            value,
            space,
            machine,
        } => {
            settings_changed(state, req, &key, &format!("setting set {key}"), || {
                state.setting_set(&key, &value, space.as_deref(), machine)
            })
        }
        ClientMsg::Preset { req, action, area, name } => {
            let mut listed = Err(String::new());
            if action == wheel_proto::PresetAction::Use {
                // A refused use writes nothing, and `listed` says why.
                settings_changed(state, None, "chat.preset", "preset use", || {
                    listed = state.preset(action, area, &name);
                    listed.as_ref().map_err(Clone::clone)?;
                    state.settings_ls(None)
                });
            } else {
                listed = state.preset(action, area, &name);
            }
            match listed {
                Ok(presets) => req.map(|req| ServerMsg::Presets { req, presets }),
                Err(message) => {
                    tracing::warn!(?action, %message, "preset refused");
                    Some(failed(req, message))
                }
            }
        }
        ClientMsg::SettingsFileEnsure {
            req,
            space,
            machine,
        } => match state.settings_file_ensure(space.as_deref(), machine) {
            Ok(()) => req.map(|req| ServerMsg::Ok { req }),
            Err(message) => {
                tracing::warn!(%message, "settings file ensure failed");
                Some(failed(req, message))
            }
        },
        ClientMsg::GuidanceLs { req, agent } => match state.guidance_ls(agent.as_deref()) {
            Ok((brief, given, files)) => req.map(|req| ServerMsg::Guidance {
                req,
                brief,
                given,
                files,
                voice_line: crate::claude::VOICE_LINE.to_owned(),
                voice_brief: crate::voice_agent::VOICE_BRIEF.to_owned(),
            }),
            Err(message) => {
                tracing::warn!(%message, "guidance ls failed");
                Some(failed(req, message))
            }
        },
        ClientMsg::GuidancePath { req, agent } => match state.guidance_path(agent.as_deref()) {
            Ok(path) => req.map(|req| ServerMsg::GuidancePath { req, path }),
            Err(message) => {
                tracing::warn!(%message, "guidance path failed");
                Some(failed(req, message))
            }
        },
        ClientMsg::SettingUnset {
            req,
            key,
            space,
            machine,
        } => {
            settings_changed(state, req, &key, &format!("setting unset {key}"), || {
                state.setting_unset(&key, space.as_deref(), machine)
            })
        }
        ClientMsg::PluginLs { req, space, pane, dir } => {
            let state = state.clone();
            let listed = tokio::task::spawn_blocking(move || state.plugin_ls(space.as_deref(), pane.as_deref(), dir.as_deref()))
                .await
                .unwrap_or_else(|e| Err(format!("plugin ls failed: {e}")));
            match listed {
                Ok(plugins) => req.map(|req| ServerMsg::Plugins { req, plugins }),
                Err(message) => {
                    tracing::warn!(%peer, %message, "plugin ls failed");
                    Some(failed(req, message))
                }
            }
        }
        ClientMsg::LinkPreview { req, address, space, pane, dir } => {
            // A provider's backend may have to start: the lookup runs in its own task.
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let reply = match state.link_preview(&address, space, pane, dir).await {
                    Ok(found) => req.map(|req| {
                        let (provider, card) = found.unzip();
                        ServerMsg::LinkPreview { req, address, provider, card }
                    }),
                    Err(message) => {
                        // The address is left out: a URL can carry a token.
                        tracing::warn!(%peer, %message, "link preview failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::PluginHelp { req, plugin, space, pane, dir } => {
            // The backend may have to start: the lookup runs in its own task, so the connection's
            // other messages are not held.
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let reply = match state.plugin_help(&plugin, space, pane, dir).await {
                    Ok(help) => req.map(|req| ServerMsg::PluginHelp { req, help }),
                    Err(message) => {
                        tracing::warn!(%peer, %plugin, %message, "plugin help failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::FeedSubscribe {
            req,
            pane,
            feed,
            params,
        } => {
            // A backend can take seconds to start: the subscribe runs in its own task, which sends
            // the reply and then forwards, so the connection's other messages are not held. The
            // handle is filed under its key before this returns, so a following unsubscribe
            // finds it.
            let key = format!("feed:{pane}:{feed}:{}", crate::backends::canonical(&params));
            let state = state.clone();
            let out = out.clone();
            let task = tokio::spawn(async move {
                // Taken before the grant check, so a change during the check is not missed.
                let grants = state.grants_changed.subscribe();
                match state.feed_subscribe(&pane, &feed, &params).await {
                    Ok((subscription, value, stale, rx)) => {
                        let _read = state.reading(&pane, &feed, &params);
                        let at = FeedAddress { req, pane, feed, params };
                        forward_feed(&state, subscription, (value, stale), rx, grants, at, out).await;
                    }
                    Err(message) => {
                        tracing::warn!(%peer, %pane, %feed, %message, "feed subscribe refused");
                        let _ = out.send(failed(req, message)).await;
                    }
                }
            });
            if let Some(old) = forwards.insert(key, task) {
                old.abort();
            }
            None
        }
        ClientMsg::PluginEmbed { req, pane, artifact } => match state.plugin_embed(&pane, &artifact) {
            Ok((found, id)) => {
                tracing::info!(%peer, %pane, %artifact, page = %id, "plugin embed");
                req.map(|req| ServerMsg::PluginEmbed { req, pane, artifact, scope: found.scope(), id })
            }
            Err(message) => {
                tracing::warn!(%peer, %pane, %artifact, %message, "plugin embed refused");
                Some(failed(req, message))
            }
        },
        ClientMsg::PluginStream { req, pane, stream } => match state.plugin_stream(&pane, &stream).await {
            Ok(socket) => {
                tracing::info!(%peer, %pane, %stream, socket = %socket.display(), "plugin stream");
                req.map(|req| ServerMsg::PluginStream { req, pane, stream, socket: socket.to_string_lossy().into_owned() })
            }
            Err(message) => {
                tracing::warn!(%peer, %pane, %stream, %message, "plugin stream refused");
                Some(failed(req, message))
            }
        },
        ClientMsg::PluginAction {
            req,
            pane,
            action,
            args,
        } => {
            // A backend can take seconds to start or to answer: the action runs in its own task,
            // so the connection's other messages are not held.
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let reply = match state.plugin_action(&pane, &action, args).await {
                    Ok(result) => req.map(|req| ServerMsg::PluginAction {
                        req,
                        pane,
                        action,
                        result,
                    }),
                    Err(message) => {
                        tracing::warn!(%peer, %pane, %action, %message, "plugin action failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::FeedUnsubscribe {
            req,
            pane,
            feed,
            params,
        } => {
            let key = format!("feed:{pane}:{feed}:{}", crate::backends::canonical(&params));
            if let Some(task) = forwards.remove(&key) {
                task.abort();
            }
            req.map(|req| ServerMsg::Ok { req })
        }
        ClientMsg::PluginLogs {
            req,
            plugin,
            space,
            tail,
        } => {
            let state = state.clone();
            let name = plugin.clone();
            let read = tokio::task::spawn_blocking(move || state.plugin_logs(&name, space.as_deref(), tail))
                .await
                .unwrap_or_else(|e| Err(format!("plugin logs failed: {e}")));
            match read {
                Ok((path, text)) => req.map(|req| ServerMsg::PluginLogs {
                    req,
                    plugin,
                    path,
                    text,
                }),
                Err(message) => Some(failed(req, message)),
            }
        }
        ClientMsg::PluginRestart { req, plugin, space } => {
            // A backend can take seconds to stop and start: the restart runs in its own task, so
            // the connection's other messages are not held.
            let state = state.clone();
            let out = out.clone();
            tokio::spawn(async move {
                let reply = match state.plugin_restart(&plugin, space.as_deref()).await {
                    Ok(()) => req.map(|req| ServerMsg::Ok { req }),
                    Err(message) => {
                        tracing::warn!(%peer, %plugin, %message, "plugin restart failed");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::PluginSource { req, pane } => {
            let state = state.clone();
            let read = {
                let pane = pane.clone();
                tokio::task::spawn_blocking(move || state.plugin_source(&pane)).await
            };
            match read {
                Ok(Ok((host, script))) => req.map(|_| ServerMsg::PluginSource {
                    req,
                    pane,
                    plugin: host.plugin,
                    plugin_pane: host.entry,
                    chunk: script.chunk,
                    source: script.source,
                    modules: script.modules,
                }),
                Ok(Err(message)) => {
                    tracing::warn!(%peer, %pane, %message, "plugin source refused");
                    Some(failed(req, message))
                }
                Err(e) => {
                    tracing::error!(%peer, %pane, error = %e, "plugin source panicked");
                    Some(failed(req, "plugin source failed".into()))
                }
            }
        }
        ClientMsg::ArtifactLs { req, space, pane, dir } => {
            match state.artifact_ls(crate::artifacts::Place { space: space.as_deref(), pane: pane.as_deref(), dir: dir.as_deref() }) {
                Ok((artifacts, resolves)) => req.map(|req| ServerMsg::Artifacts {
                    req,
                    artifacts,
                    resolves,
                }),
                Err(message) => {
                    tracing::warn!(%peer, %message, "artifact ls failed");
                    Some(failed(req, message))
                }
            }
        }
        // On a task of its own, never inline: a run waits for a person to answer its permission
        // request, and this connection has to keep reading frames meanwhile — the answer may be
        // coming from this very client, and its terminals' input is on the same socket.
        ClientMsg::ArtifactRefresh { req, pane } => {
            let out = out.clone();
            // Started here, in frame order; only the wait for the run is on the task.
            let run = state.refresh_pane(&pane);
            tokio::spawn(async move {
                let result = match run {
                    Ok(wait) => wait.await,
                    Err(message) => Err(message),
                };
                let reply = match result {
                    Ok(refresh) => req.map(|req| ServerMsg::Refresh { req, refresh }),
                    Err(message) => {
                        tracing::warn!(%peer, %pane, %message, "artifact refresh refused");
                        Some(failed(req, message))
                    }
                };
                if let Some(reply) = reply {
                    let _ = out.send(reply).await;
                }
            });
            None
        }
        ClientMsg::ArtifactState {
            req,
            pane,
            key,
            wait_ms,
        } => match state.page(&pane) {
            Err(message) => {
                tracing::warn!(%peer, %pane, %message, "artifact state refused");
                Some(failed(req, message))
            }
            Ok(page) => {
                let out = out.clone();
                // On a task of its own: a wait must not stop this connection reading frames.
                tokio::spawn(async move {
                    let (values, timed_out) = match (&key, wait_ms) {
                        (Some(key), Some(ms)) => {
                            page.wait_for(key, Duration::from_millis(ms)).await
                        }
                        _ => (page.values(key.as_deref()), false),
                    };
                    tracing::info!(%peer, %pane, ?key, ?wait_ms, keys = values.len(), timed_out, "artifact state read");
                    if let Some(req) = req {
                        let _ = out
                            .send(ServerMsg::PageState {
                                req,
                                values,
                                timed_out,
                            })
                            .await;
                    }
                });
                None
            }
        },
        ClientMsg::ArtifactData { req, pane, value } => match state.page(&pane) {
            Err(message) => {
                tracing::warn!(%peer, %pane, %message, "artifact data refused");
                Some(failed(req, message))
            }
            Ok(_) if value.to_string().len() > crate::page::MAX_VALUE => {
                Some(failed(req, "the value is over 1 MiB".into()))
            }
            Ok(page) => {
                page.push(value);
                req.map(|req| ServerMsg::Ok { req })
            }
        },
        ClientMsg::PageWatch { req, pane } => {
            // A mirror shows its source's page, as its `.wheel/events` path is sent to the source's.
            let source = {
                let spaces = state.spaces.lock().unwrap();
                wheel_proto::shown_pane(&spaces.spaces, &pane).map(|(source, _)| source.to_owned())
            }
            .unwrap_or_else(|| pane.clone());
            match state.page(&source) {
                Err(message) => {
                    tracing::warn!(%peer, %pane, %message, "page watch refused");
                    Some(failed(req, message))
                }
                Ok(page) => {
                    let task = tokio::spawn(forward_page(page, pane.clone(), out.clone()));
                    if let Some(old) = forwards.insert(format!("page:{pane}"), task) {
                        old.abort();
                    }
                    req.map(|req| ServerMsg::Ok { req })
                }
            }
        }
        ClientMsg::PageUnwatch { req, pane } => {
            if let Some(task) = forwards.remove(&format!("page:{pane}")) {
                task.abort();
            }
            req.map(|req| ServerMsg::Ok { req })
        }
        ClientMsg::TermClose { req, id } => term_done(req, &id, state.term_close(&id)),
        ClientMsg::TermDetach { id } => {
            tracing::info!(%peer, term = %id, "detach");
            state.release_sizes(peer, Some(&id));
            None
        }
        ClientMsg::TermResize {
            req,
            id,
            cols,
            rows,
        } => {
            let result = state.request_size(peer, &id, cols.max(1), rows.max(1));
            if result.is_ok() {
                tracing::info!(term = %id, cols, rows, "resize");
            }
            term_done(req, &id, result.map_err(|e| e.to_string()))
        }
    };
    reply
}

/// Move an agent into another conversation — a fresh one, or the past one `load` names — off the
/// connection's own task, and reply with the conversation it ended up in.
fn spawn_switch(
    state: &Arc<AppState>,
    out: &mpsc::Sender<ServerMsg>,
    req: Option<u64>,
    agent: String,
    load: SwitchTo,
    peer: SocketAddr,
) {
    let (state, out) = (state.clone(), out.clone());
    tokio::spawn(async move {
        let switched = match state.resolve_agent(&agent) {
            Ok(found) => {
                // Two agents writing one transcript would fork it.
                let claimed = match &load {
                    SwitchTo::Resume(id) => state.claim_conversation(id, &found.agent).map(|()| id.as_str()),
                    _ => Ok(""),
                };
                match claimed {
                    Ok(id) => {
                        let result = found.agent.switch_conversation(load.clone()).await;
                        if !id.is_empty() {
                            state.switching_into.lock().unwrap().remove(id);
                        }
                        result
                    }
                    Err(holder) => Err(format!(
                        "agent {holder} is already in that conversation; resuming it here would fork it"
                    )),
                }
            }
            Err(message) => Err(message),
        };
        let reply = match switched {
            Ok(id) => {
                tracing::info!(%peer, %agent, conversation = %id, resumed = matches!(load, SwitchTo::Resume(_)), "agent conversation changed");
                req.map(|req| ServerMsg::Conversation { req, agent, id })
            }
            Err(message) => {
                tracing::warn!(%peer, %agent, resumed = matches!(load, SwitchTo::Resume(_)), %message, "agent conversation change failed");
                Some(failed(req, message))
            }
        };
        if let Some(reply) = reply {
            let _ = out.send(reply).await;
        }
    });
}

/// The reply to a request with no result of its own: `ok` when it carried a `req`.
fn done(req: Option<u64>, result: Result<(), String>) -> Option<ServerMsg> {
    match result {
        Ok(()) => req.map(|req| ServerMsg::Ok { req }),
        Err(message) => Some(failed(req, message)),
    }
}

/// The error for a frame that did not parse. A frame carrying a `req` gets the error under that
/// `req`, so the client waiting on it hears at once. An `op` this build has no variant for is
/// named as unsupported; a known op with bad fields keeps serde's message.
fn unparsed_reply(text: &str, error: &serde_json::Error) -> ServerMsg {
    let raw: Option<serde_json::Value> = serde_json::from_str(text).ok();
    let req = raw
        .as_ref()
        .and_then(|v| v.get("req"))
        .and_then(|v| v.as_u64());
    let op = raw
        .as_ref()
        .and_then(|v| v.get("op"))
        .and_then(|v| v.as_str());
    // Parsing the op alone: only an op with no variant fails as "unknown variant"; a known op
    // fails on its missing fields instead.
    let op_unknown = op.is_some_and(|op| {
        serde_json::from_value::<ClientMsg>(serde_json::json!({ "op": op }))
            .is_err_and(|e| e.to_string().starts_with("unknown variant"))
    });
    let message = match op {
        Some(op) if op_unknown => {
            format!(
                "this wheeld doesn't support {op}; it may be older than the client that sent it"
            )
        }
        _ => format!("bad message: {error}"),
    };
    failed(req, message)
}

/// `pane_inspect` `record`: `arg` is the seconds, `path` the movie file. Returns the path written.
async fn record_request(
    state: &AppState,
    pane: &str,
    arg: Option<String>,
    path: Option<String>,
    side: crate::render::Side,
    composite: bool,
) -> Result<(String, crate::render::Recording), String> {
    let path = path.ok_or("record needs a path")?;
    let seconds = arg
        .as_deref()
        .and_then(|a| a.trim().parse::<u64>().ok())
        .ok_or("record needs a whole number of seconds")?;
    let recording = state.pane_record(pane, seconds, &path, side, composite).await?;
    Ok((path, recording))
}

/// The pane, feed and params a feed subscription was made with, and its request id.
struct FeedAddress {
    req: Option<u64>,
    pane: String,
    feed: String,
    params: serde_json::Value,
}

/// Send a feed subscriber its value, then each change until the connection or the feed ends. The
/// subscription lives as long as this task: aborting it unsubscribes. The reply (with the
/// subscribe's `req`) carries the feed's value: with `value` None the backend has published
/// nothing yet, so the reply waits for its first `feed/update`, as a reader that drew the empty
/// placeholder would take it for the feed's value (a pane shot cut before the posts arrive).
async fn forward_feed(
    state: &AppState,
    mut subscription: crate::backends::Subscription,
    (value, stale): (Option<serde_json::Value>, bool),
    mut rx: broadcast::Receiver<crate::backends::Update>,
    mut grants: broadcast::Receiver<()>,
    at: FeedAddress,
    out: mpsc::Sender<ServerMsg>,
) {
    use crate::backends::Update;
    let msg = |req, value, patch, stale| ServerMsg::FeedUpdate {
        req,
        pane: at.pane.clone(),
        feed: at.feed.clone(),
        params: at.params.clone(),
        value,
        patch,
        stale,
    };
    // The reply's `req`, until the reply is sent.
    let mut reply = at.req;
    if let Some(value) = value {
        if out.send(msg(reply.take(), Some(value), None, stale)).await.is_err() {
            return;
        }
    }
    loop {
        let next = tokio::select! {
            changed = grants.recv() => {
                if matches!(changed, Err(broadcast::error::RecvError::Closed)) {
                    return;
                }
                // The pane closed, changed kind or lost the read in its manifest: the
                // subscription ends and the client is told why.
                if let Err(message) = state.feed_grant(&at.pane, &at.feed).await {
                    tracing::warn!(pane = %at.pane, feed = %at.feed, %message, "feed subscription ended");
                    let _ = out.send(failed(at.req, message)).await;
                    return;
                }
                // A stored-value read follows its pane: moved to another space, or showing another
                // plugin, the same params name another slot, so the read starts again on it.
                if state.store_slot_moved(&at.pane, &at.feed, &at.params, subscription.params()) {
                    match state.feed_subscribe(&at.pane, &at.feed, &at.params).await {
                        Ok((fresh, value, stale, fresh_rx)) => {
                            subscription = fresh;
                            rx = fresh_rx;
                            tracing::info!(pane = %at.pane, "store feed moved to the pane's new slot");
                            if let Some(value) = value {
                                if out.send(msg(reply.take(), Some(value), None, stale)).await.is_err() {
                                    return;
                                }
                            }
                        }
                        Err(message) => {
                            let _ = out.send(failed(at.req, message)).await;
                            return;
                        }
                    }
                }
                continue;
            }
            update = rx.recv() => update,
        };
        let next = match next {
            Ok(Update::Value(value)) => msg(reply.take(), Some(value), None, false),
            Ok(Update::Patch(patch)) if reply.is_none() => msg(None, None, Some(patch), false),
            Ok(Update::Stale(value)) => msg(reply.take(), Some(value), None, true),
            // The reply carries a whole value, never a patch; and a reader that fell behind takes
            // a fresh value and a fresh receiver together, as the old one would replay patches
            // the value already holds.
            Ok(Update::Patch(_)) | Err(broadcast::error::RecvError::Lagged(_)) => {
                let (value, stale, fresh) = subscription.resync();
                rx = fresh;
                msg(reply.take(), Some(value), None, stale)
            }
            Err(broadcast::error::RecvError::Closed) => return,
        };
        if out.send(next).await.is_err() {
            return;
        }
    }
}

/// Send each value pushed into `page` to `out` as `page_data` for `pane`, the latest one first, as
/// its `.wheel/events` stream does; ends when the connection's outbox closes.
async fn forward_page(page: Arc<crate::page::Page>, pane: String, out: mpsc::Sender<ServerMsg>) {
    let mut rx = page.subscribe();
    let mut seen = 0;
    loop {
        if let Some((seq, value)) = page.data_after(seen) {
            seen = seq;
            let msg = ServerMsg::PageData { pane: pane.clone(), data: value.to_string() };
            if out.send(msg).await.is_err() {
                return;
            }
            continue;
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// A reply waiting for its request number.
type StoreReply = Box<dyn FnOnce(u64) -> ServerMsg + Send>;

/// Queue a store op on the store's thread (SQLite blocks on disk and on its lock, and a
/// connection's ops must run in the order it sent them) and send its reply, or the store's
/// refusal, on `out`. The reply goes through the runtime, so a client that stops reading never
/// holds up the store's thread.
fn spawn_store(
    state: &Arc<AppState>,
    out: &mpsc::Sender<ServerMsg>,
    req: Option<u64>,
    peer: SocketAddr,
    op: impl FnOnce(&crate::store::Store) -> Result<StoreReply, String> + Send + 'static,
) {
    let runtime = tokio::runtime::Handle::current();
    let answer = move |out: mpsc::Sender<ServerMsg>, result: Result<StoreReply, String>| {
        let reply = match result {
            Ok(reply) => req.map(reply),
            Err(message) => {
                tracing::info!(%peer, %message, "store op refused");
                Some(failed(req, message))
            }
        };
        if let Some(reply) = reply {
            runtime.spawn(async move {
                let _ = out.send(reply).await;
            });
        }
    };
    let queued = match &state.store {
        Ok(queue) => {
            let (out, answer) = (out.clone(), answer.clone());
            queue.run(Box::new(move |store| answer(out, op(store))))
        }
        Err(why) => Err(format!("plugin storage is unavailable: {why}")),
    };
    if let Err(message) = queued {
        answer(out.clone(), Err(message));
    }
}

/// A client op never carries a secret value: the entry says it is there, with a null value.
/// The error reply to a request that is not a terminal op.
fn failed(req: Option<u64>, message: String) -> ServerMsg {
    ServerMsg::Error {
        req,
        term: None,
        message,
    }
}

/// The reply to a terminal op: `ok` when it carried a `req`, or an error naming terminal `id`.
fn term_done(req: Option<u64>, id: &str, result: Result<(), String>) -> Option<ServerMsg> {
    match result {
        Ok(()) => req.map(|req| ServerMsg::Ok { req }),
        Err(message) => {
            // Debug, like input: a client typing into a terminal that is gone fails per keystroke.
            tracing::debug!(term = %id, error = %message, "terminal op failed");
            Some(ServerMsg::Error {
                req,
                term: Some(id.to_string()),
                message,
            })
        }
    }
}

/// The reply to a request about one artifact: the record it read off disk. A record with problems
/// is a success — the problems are what the caller asked for.
fn one_artifact(
    req: Option<u64>,
    result: Result<wheel_proto::ArtifactInfo, String>,
    via: &str,
) -> Option<ServerMsg> {
    match result {
        Ok(artifact) => req.map(|req| ServerMsg::Artifact { req, artifact }),
        Err(message) => {
            tracing::warn!(via, %message, "artifact request refused");
            Some(failed(req, message))
        }
    }
}

/// The reply to a built-in request: every built-in as it now stands.
fn builtins_reply(
    req: Option<u64>,
    result: Result<Vec<wheel_proto::BuiltinInfo>, String>,
    via: &str,
) -> Option<ServerMsg> {
    match result {
        Ok(builtins) => req.map(|req| ServerMsg::Builtins { req, builtins }),
        Err(message) => {
            tracing::warn!(via, %message, "built-in request refused");
            Some(failed(req, message))
        }
    }
}

/// The reply to a settings request: every setting as the daemon resolved it, labelled with the
/// space it resolved them for. That space is what the daemon resolved against, never the echo of
/// the request: a caller that named none is told which space it got.
fn settings_reply(
    req: Option<u64>,
    result: Result<(Option<String>, Vec<wheel_proto::SettingInfo>), String>,
    via: &str,
) -> Option<ServerMsg> {
    match result {
        Ok((space, settings)) => req.map(|req| ServerMsg::Settings {
            req: Some(req),
            space,
            settings,
        }),
        Err(message) => {
            tracing::warn!(via, %message, "settings request refused");
            Some(failed(req, message))
        }
    }
}

/// Makes a write or a removal of a setting and replies to it, after every connection hears it,
/// labelled with the space the list was resolved for — a machine-wide change alters what every
/// space falls back to, so a client holding another space's view asks again for that space.
fn settings_changed(
    state: &AppState,
    req: Option<u64>,
    key: &str,
    via: &str,
    write: impl FnOnce() -> Result<(Option<String>, Vec<wheel_proto::SettingInfo>), String>,
) -> Option<ServerMsg> {
    let result = state.settings_write_and_tell(write);
    if result.is_ok() && key.starts_with("usage.") {
        state.usage_changed();
    }
    settings_reply(req, result, via)
}

/// The reply to a request that made something: `created` with its id.
fn created(req: Option<u64>, result: Result<String, String>) -> Option<ServerMsg> {
    match result {
        Ok(id) => req.map(|req| ServerMsg::Created {
            req,
            id,
            placed_by: None,
            file: None,
        }),
        Err(message) => Some(failed(req, message)),
    }
}

/// Stream an agent's conversation to one client: the transcript so far, then live events. Holds
/// the agent weakly, so the stream ends once the agent has ended and is dropped.
///
/// Three things send the transcript again: attaching, falling far enough behind that events were
/// dropped, and the agent moving to another conversation. A client replaces its whole transcript
/// with whatever arrives, so it never has to tell them apart — and a resend it did not strictly
/// need costs it nothing but the bytes.
fn forward_agent(
    agent: Arc<Agent>,
    req: Option<u64>,
    out: mpsc::Sender<ServerMsg>,
    peer: SocketAddr,
) -> JoinHandle<()> {
    tokio::spawn(stream_agent(agent, req, out, peer))
}

/// [`forward_agent`] for the agent `name` a pane names before it has started: waits for it to
/// start, then streams it. Ends with the refusal an attach gets once no pane names the agent.
fn attach_when_started(
    state: Arc<AppState>,
    name: String,
    req: Option<u64>,
    out: mpsc::Sender<ServerMsg>,
    peer: SocketAddr,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        // Subscribed before the first look, so an agent that starts in between is not missed.
        let mut added = state.agent_added.subscribe();
        // A layout change on `global` can close the pane, which ends the wait.
        let mut global = state.global.subscribe();
        loop {
            // Asked before the agent is looked up: asked after, one that starts in between reads as gone.
            let named = state.named_agent(&name).is_some();
            match state.agent(&name) {
                Ok(agent) => return stream_agent(agent, req, out, peer).await,
                Err(message) if !named => {
                    let _ = out.send(failed(req, message)).await;
                    return;
                }
                Err(_) => {}
            }
            tokio::select! {
                changed = added.changed() => if changed.is_err() { return },
                event = global.recv() => if let Err(broadcast::error::RecvError::Closed) = event { return },
            }
        }
    })
}

/// [`forward_agent`]'s stream, run in the task that calls it.
async fn stream_agent(
    agent: Arc<Agent>,
    req: Option<u64>,
    out: mpsc::Sender<ServerMsg>,
    peer: SocketAddr,
) {
    let name = agent.name.clone();
    let weak = Arc::downgrade(&agent);
    drop(agent);
    let mut req = req;
    loop {
        // Subscribed before the transcript is read, so a conversation that changes between the
        // two is seen as a change rather than missed.
        let Some((mut switched, attachment)) = weak
            .upgrade()
            .map(|s| (s.conversation_changes(), s.attach()))
        else {
            return;
        };
        let AgentAttachment {
            state,
            events,
            config,
            context,
            mut rx,
        } = attachment;
        tracing::info!(%peer, agent = %name, events = events.len(), config = config.len(), "agent attach");
        if out
            .send(ServerMsg::AgentAttached {
                req: req.take(),
                agent: name.clone(),
                state,
                events,
                config,
                context,
                now: wheel_proto::unix_ms_now(),
            })
            .await
            .is_err()
        {
            return;
        }
        // Read when it is sent, not with the transcript: a dismissal landing in between has
        // already told this connection it is down, and a copy taken earlier would put it back.
        let commands = weak.upgrade().and_then(|s| s.commands());
        if let Some(commands) = commands {
            let up = ServerMsg::AgentCommands {
                agent: name.clone(),
                commands,
            };
            if out.send(up).await.is_err() {
                return;
            }
        }
        let footer = weak.upgrade().map(|s| s.footer());
        if let Some(footer) = footer {
            let up = ServerMsg::AgentFooter {
                agent: name.clone(),
                footer,
            };
            if out.send(up).await.is_err() {
                return;
            }
        }
        let title = weak.upgrade().and_then(|s| s.title());
        if let Some(title) = title {
            let up = ServerMsg::AgentTitle {
                agent: name.clone(),
                title: Some(title),
            };
            if out.send(up).await.is_err() {
                return;
            }
        }
        let notice = weak.upgrade().and_then(|s| s.notice());
        if let Some(notice) = notice {
            let up = ServerMsg::AgentNotice {
                agent: name.clone(),
                notice: Some(notice),
            };
            if out.send(up).await.is_err() {
                return;
            }
        }
        loop {
            // Biased to the events: an agent that ends drops both channels at once, and the
            // `agent ended` error it queued first must reach the client before the closed
            // watch ends this task.
            let event = tokio::select! {
                biased;
                event = rx.recv() => event,
                changed = switched.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    tracing::info!(%peer, agent = %name, "the agent is in another conversation; resending the transcript");
                    break;
                }
            };
            match event {
                Ok(event) => {
                    let msg = ServerMsg::Agent {
                        agent: name.clone(),
                        event,
                    };
                    if out.send(msg).await.is_err() {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(%peer, agent = %name, skipped, "client fell behind an agent; resending the transcript");
                    break;
                }
                Err(broadcast::error::RecvError::Closed) => return,
            }
        }
    }
}

/// The folder under the instance directory where `diagram` and `svg_image` leave their PNGs for
/// the client to read with `GET /file`.
pub(crate) const DRAWINGS: &str = "drawings";
/// How many drawings the folder keeps; the oldest go first.
const DRAWINGS_KEPT: usize = 256;

/// Keep `png` in `dir` under a name its bytes decide, and return its path; the folder keeps the
/// newest [`DRAWINGS_KEPT`].
pub(crate) fn keep_drawing(dir: &std::path::Path, png: &[u8]) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    let hash = Sha256::digest(png);
    let name: String = hash[..16].iter().map(|b| format!("{b:02x}")).collect();
    let file = dir.join(format!("{name}.png"));
    if !file.exists() {
        // Unique per call: two requests for the same drawing at once must not share a temp file.
        static TEMPS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let temp = dir.join(format!(".{name}.{}.{}", std::process::id(), TEMPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::write(&temp, png)
            .and_then(|()| std::fs::rename(&temp, &file))
            .map_err(|e| {
                let _ = std::fs::remove_file(&temp);
                format!("cannot write {}: {e}", file.display())
            })?;
    }
    // Asked again, a drawing is the newest: a busy chat's diagrams stay while old ones go.
    let _ = std::fs::File::options().write(true).open(&file).and_then(|f| f.set_modified(std::time::SystemTime::now()));
    let mut kept: Vec<(std::time::SystemTime, std::path::PathBuf)> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "png"))
                .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
                .collect()
        })
        .unwrap_or_default();
    if kept.len() > DRAWINGS_KEPT {
        kept.sort();
        for (_, old) in &kept[..kept.len() - DRAWINGS_KEPT] {
            let _ = std::fs::remove_file(old);
        }
    }
    Ok(file.to_string_lossy().into_owned())
}

/// The `diagram` reply for a PNG drawn at `width` × `height` points, kept in `dir`.
fn drawing_reply(req: u64, png: &[u8], width: f32, height: f32, dir: &std::path::Path) -> ServerMsg {
    match keep_drawing(dir, png) {
        Ok(path) => ServerMsg::Diagram { req, path: Some(path), width, height, error: None },
        Err(error) => ServerMsg::Diagram { req, path: None, width: 0., height: 0., error: Some(error) },
    }
}

/// Answer `diagram`: `source` laid out in `palette` and drawn at `scale`, or why it did not lay out.
fn diagram(req: u64, source: &str, p: wheel_proto::DiagramPalette, scale: f32, dir: &std::path::Path) -> ServerMsg {
    let palette = wheel_diagrams::Palette {
        background: p.background,
        fill: p.fill,
        fill_alt: p.fill_alt,
        ground: p.ground,
        border: p.border,
        cluster_border: p.cluster_border,
        line: p.line,
        text: p.text,
    };
    let drawn = wheel_diagrams::layout(source, &palette)
        .and_then(|(svg, width, height)| Ok((wheel_diagrams::png(&svg, scale)?, width, height)));
    match drawn {
        Ok((png, width, height)) => {
            tracing::info!(req, bytes = source.len(), png = png.len(), width, height, "diagram");
            drawing_reply(req, &png, width, height, dir)
        }
        Err(error) => {
            tracing::info!(req, bytes = source.len(), error, "diagram did not lay out");
            ServerMsg::Diagram { req, path: None, width: 0., height: 0., error: Some(error) }
        }
    }
}

/// Answer `svg_image`: a reply's SVG drawn at `scale`, or why it did not draw.
fn svg_image(req: u64, svg: &str, scale: f32, dir: &std::path::Path) -> ServerMsg {
    match wheel_diagrams::svg_png(svg, scale) {
        Ok((png, width, height)) => {
            tracing::info!(req, bytes = svg.len(), png = png.len(), width, height, "svg image");
            drawing_reply(req, &png, width, height, dir)
        }
        Err(error) => {
            tracing::info!(req, bytes = svg.len(), error, "svg image did not draw");
            ServerMsg::Diagram { req, path: None, width: 0., height: 0., error: Some(error) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wheel_proto::{NewPaneKind, Node, PluginPaneRef};

    #[tokio::test]
    async fn a_feed_subscribe_is_answered_with_the_backends_first_value_not_the_empty_one() {
        let base = tempfile::tempdir().unwrap();
        let state = AppState::new("/dev/null".into(), "t".into(), base.path().join("inst"), "/bin/false".into());
        let hub = &state.backends.hub;
        let params = serde_json::json!({});
        let (subscription, value, stale, rx) = hub.subscribe("src", "posts", &params, None);
        let grants = state.grants_changed.subscribe();
        let (out, mut sent) = mpsc::channel(8);
        let at = FeedAddress { req: Some(7), pane: "p1".into(), feed: "feed.posts".into(), params: params.clone() };
        let forward = {
            let state = state.clone();
            tokio::spawn(async move { forward_feed(&state, subscription, (value, stale), rx, grants, at, out).await })
        };
        assert!(
            tokio::time::timeout(Duration::from_millis(200), sent.recv()).await.is_err(),
            "no reply before the backend sends the feed's value"
        );
        let posts = serde_json::json!({"posts": [{"id": 1}]});
        hub.apply("src", "posts", &params, crate::backends::Update::Value(posts.clone())).unwrap();
        match sent.recv().await.unwrap() {
            ServerMsg::FeedUpdate { req, value, stale, .. } => {
                assert_eq!((req, value, stale), (Some(7), Some(posts), false), "the reply carries the first value");
            }
            other => panic!("expected the reply, got {other:?}"),
        }
        hub.apply("src", "posts", &params, crate::backends::Update::Value(serde_json::json!({"posts": []}))).unwrap();
        match sent.recv().await.unwrap() {
            ServerMsg::FeedUpdate { req, .. } => assert_eq!(req, None, "later changes are not the reply"),
            other => panic!("expected a change, got {other:?}"),
        }
        forward.abort();
    }

    #[test]
    fn a_drawing_is_kept_once_under_its_bytes_and_the_folder_keeps_the_newest() {
        let dir = tempfile::tempdir().unwrap();
        let first = keep_drawing(dir.path(), b"one").unwrap();
        assert_eq!(keep_drawing(dir.path(), b"one").unwrap(), first);
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&first).unwrap().set_modified(old).unwrap();
        for n in 0..DRAWINGS_KEPT {
            keep_drawing(dir.path(), format!("other {n}").as_bytes()).unwrap();
        }
        let count = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(count, DRAWINGS_KEPT);
        assert!(!std::path::Path::new(&first).exists(), "the oldest drawing went");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn callers_asking_for_status_at_once_share_a_build_and_keep_their_own_req() {
        let base = crate::test_support::scratch();
        let state = AppState::new(String::new(), "t".into(), base.join("inst"), PathBuf::new());
        let asks = (1..=8u64).map(|i| {
            let state = state.clone();
            tokio::spawn(async move { (i, state.status(Some(i)).await) })
        });
        for ask in futures_util::future::join_all(asks).await {
            let (i, msg) = ask.unwrap();
            assert_eq!(msg.req(), Some(i), "a shared build kept another caller's req");
        }
        let builds = state.status_builds.load(Ordering::SeqCst);
        assert!(builds <= 2, "eight callers at once built {builds} statuses");
        // An ask after those builds finished gets a new one.
        state.status(None).await;
        assert_eq!(state.status_builds.load(Ordering::SeqCst), builds + 1);
    }

    /// A restore's agent can start at any moment of an attach that waits for it. Holding the layout
    /// lock stops the waiter between asking for the agent and asking which pane names it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_attach_waiting_for_an_agent_streams_one_that_starts_while_it_looks() {
        let base = crate::test_support::scratch();
        let state = AppState::new("/dev/null".into(), "t".into(), base.join("inst"), "/bin/false".into());
        // A stand-in agent: it ignores its flags and runs until its input closes.
        let stand_in = base.join("agent");
        std::fs::write(&stand_in, "#!/bin/sh\nexec cat >/dev/null\n").unwrap();
        std::fs::set_permissions(&stand_in, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        state.setting_set("agent.claude.command", stand_in.to_str().unwrap(), None, true).unwrap();
        // With a home set, the start never waits on this machine's login shell for one.
        state.setting_set("agent.claude.home", base.to_str().unwrap(), None, true).unwrap();
        let space = state.space_create(Some(base.display().to_string()), None, None, None).unwrap();
        let Node::Pane { id: pane, .. } = space.root else { panic!("a new space is one pane") };
        // The stand-in never reports ready, so the start is left once the agent exists.
        let start = state.pane_start(&space.id, Some(pane), wheel_proto::StartKind::Agent, Default::default());
        let _ = tokio::time::timeout(Duration::from_secs(1), start).await;
        let name = state.agents.lock().unwrap().keys().next().cloned().unwrap();
        // Back to not started, as a restore keeps it.
        let agent = state.agents.lock().unwrap().remove(&name).unwrap();
        let (out, mut sent) = mpsc::channel(64);
        {
            let _layout = state.spaces.lock().unwrap();
            attach_when_started(state.clone(), name.clone(), None, out, "127.0.0.1:1".parse().unwrap());
            std::thread::sleep(Duration::from_millis(300));
            state.agents.lock().unwrap().insert(name.clone(), agent);
        }
        let first = tokio::time::timeout(Duration::from_secs(10), sent.recv()).await.unwrap().unwrap();
        assert!(matches!(first, ServerMsg::AgentAttached { .. }), "{first:?}");
    }

    /// A status built before a layout change is sent with the layout as it is now, and a layout
    /// older than one already sent is not sent, so a client never goes back to an older layout.
    #[tokio::test]
    async fn a_connection_is_never_sent_an_older_layout_after_a_newer_one() {
        let base = crate::test_support::scratch();
        let state = AppState::new(String::new(), "t".into(), base.join("inst"), PathBuf::new());
        let ids = |m: &ServerMsg| match m {
            ServerMsg::Status { spaces, .. } | ServerMsg::Spaces { spaces, .. } => spaces.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
            _ => vec![],
        };
        let mut events = state.global.subscribe();
        let mut stale = state.status(None).await;
        let made = state.space_create(Some(base.display().to_string()), None, None, None).unwrap();
        let mut newer = loop {
            match events.recv().await.unwrap() {
                m @ ServerMsg::Spaces { .. } => break m,
                _ => {}
            }
        };
        let mut older = ServerMsg::Spaces { spaces: vec![], sessions: vec![], rev: 0 };
        let mut written = 0;
        assert!(newest_layout(&mut newer, &mut written, state.layout_rev.load(Ordering::SeqCst), || state.listing_at()));
        assert!(!ids(&stale).contains(&made.id), "the status was built before the space");
        assert!(newest_layout(&mut stale, &mut written, state.layout_rev.load(Ordering::SeqCst), || state.listing_at()));
        assert!(ids(&stale).contains(&made.id), "the status sent after the newer layout lacks {}: {:?}", made.id, ids(&stale));
        assert!(!newest_layout(&mut older, &mut written, state.layout_rev.load(Ordering::SeqCst), || state.listing_at()), "a layout older than the one sent went out");
        assert_eq!(written, 1);
    }

    /// A folder reached through a symlink is held and reported as its real path, so a client
    /// comparing a space's folder with a directory setting finds the space.
    #[test]
    fn a_space_folder_and_a_directory_setting_are_resolved_through_symlinks() {
        let base = crate::test_support::scratch();
        let real = base.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let real = std::fs::canonicalize(&real).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let machine = base.join("wheel.toml");
        std::fs::write(
            &machine,
            format!("[agent.claude]\nhome = \"{}\"\n", link.display()),
        )
        .unwrap();
        let state = AppState::with_machine_file(
            "/dev/null".into(),
            "t".into(),
            base.join("inst"),
            machine.clone(),
            "/bin/false".into(),
        );
        let space = state
            .space_create(Some(link.display().to_string()), None, None, None)
            .unwrap();
        assert_eq!(space.first_cwd(), Some(real.display().to_string().as_str()));
        let (_, settings) = state.settings_ls(None).unwrap();
        let dir = settings.iter().find(|s| s.key == "agent.claude.home").unwrap();
        assert_eq!(dir.value, real.display().to_string());
        assert_eq!(dir.machine.as_deref(), Some(link.display().to_string().as_str()), "the file's own text stays as written");
        // A folder listed through the link is listed under its own path.
        let (_, dirs, _) = state.dir_list(&base.display().to_string());
        let listed = dirs.iter().find(|d| d.name == "link").unwrap();
        assert_eq!(listed.path, link.display().to_string());
    }

    /// A feed forward ends with the refusal when the pane that held the grant changes kind. The
    /// state, the plugin folder and the spaces are real; only the connection is a channel.
    #[tokio::test]
    async fn the_stream_relay_carries_bytes_both_ways_and_ends_with_the_backend() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (relay_end, mut backend) = tokio::net::UnixStream::pair().unwrap();
        let (to_client, mut client_reads) = tokio::sync::mpsc::unbounded_channel::<Message>();
        let (client_writes, from_client) = tokio::sync::mpsc::unbounded_channel::<Message>();
        let sink = Box::pin(futures_util::sink::unfold(to_client, |to, m: Message| async move {
            to.send(m).map(|_| to).map_err(|_| ())
        }));
        let stream = Box::pin(futures_util::stream::unfold(from_client, |mut from| async move { from.recv().await.map(|m| (m, from)) }));
        let relay = tokio::spawn(super::pump(sink, stream, relay_end));
        backend.write_all(b"frame").await.unwrap();
        assert_eq!(client_reads.recv().await, Some(Message::Binary(b"frame".to_vec().into())));
        client_writes.send(Message::Binary(b"key".to_vec().into())).unwrap();
        let mut got = [0u8; 3];
        backend.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"key");
        drop(backend);
        relay.await.unwrap();
        assert_eq!(client_reads.recv().await, None, "the client's side closes when the backend's does");
    }

    #[tokio::test]
    async fn a_feed_forward_ends_with_an_error_when_its_pane_changes_kind() {
        let base = crate::test_support::scratch();
        let space_dir = base.join("space");
        let package = space_dir.join(".wheel/plugins/reader");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("main.luau"), "return {}").unwrap();
        std::fs::write(
            package.join("wheel-plugin.toml"),
            "[plugin]\nid = \"reader\"\nversion = \"0.1.0\"\n\n[[pane]]\nid = \"main\"\ntitle = \"Reader\"\nscript = \"main.luau\"\nreads = [\"wheel.spaces\"]\n",
        )
        .unwrap();
        let state = AppState::new("/dev/null".into(), "t".into(), base.join("inst"), "/bin/false".into());
        let space = state
            .space_create(
                Some(space_dir.to_str().unwrap().into()),
                None,
                None,
                None,
            )
            .unwrap();
        let Node::Pane { id: pane, .. } = space.root else { panic!("a new space is one pane") };
        let plugin = PluginPaneRef { plugin: "reader".into(), pane: "main".into() };
        state
            .pane_set_kind(&pane, NewPaneKind::Plugin, None, None, None, Some(plugin))
            .await
            .unwrap();

        let grants = state.grants_changed.subscribe();
        let params = serde_json::json!({});
        let (subscription, value, stale, rx) = state.feed_subscribe(&pane, "wheel.spaces", &params).await.unwrap();
        let (out, mut sent) = mpsc::channel(8);
        let at = FeedAddress { req: Some(7), pane: pane.clone(), feed: "wheel.spaces".into(), params };
        let forward = {
            let state = state.clone();
            tokio::spawn(async move { forward_feed(&state, subscription, (value, stale), rx, grants, at, out).await })
        };
        match sent.recv().await.unwrap() {
            ServerMsg::FeedUpdate { req, feed, .. } => assert_eq!((req, feed.as_str()), (Some(7), "wheel.spaces")),
            other => panic!("expected the first value, got {other:?}"),
        }

        // A grant that still holds ends nothing.
        let _ = state.grants_changed.send(());
        tokio::task::yield_now().await;
        assert!(!forward.is_finished(), "the grant still holds");

        state
            .pane_set_kind(&pane, NewPaneKind::Browser, None, None, Some("https://example.com".into()), None)
            .await
            .unwrap();
        let _ = state.grants_changed.send(());
        match sent.recv().await.unwrap() {
            ServerMsg::Error { req, message, .. } => {
                assert_eq!(req, Some(7), "the refusal answers the subscribe");
                assert!(message.contains("is not a plugin pane"), "{message}");
            }
            other => panic!("expected the refusal, got {other:?}"),
        }
        forward.await.unwrap();
    }
}
