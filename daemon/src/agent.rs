//! Agents. Each one belongs to an agent pane, is named `w<n>` and runs in its space's
//! directory with the person's Claude configuration and Wheel's brief (ADR-0002), through the agent
//! interface (`crate::driver`). Messages queue and run one turn at a time; the conversation is kept
//! so a client that attaches later sees it; when the agent process stops, the daemon starts a new
//! one and the queue carries on. An agent ends when its pane closes or changes kind, or gives up
//! when its agent stops `Restart::tries` times in a row before it is ready.
//!
//! An agent remembers the agent's own id for its conversation, and an agent pane saves it. A
//! agent restored from a saved layout resumes that conversation, and the history the agent's
//! store holds for it becomes the transcript; when the store no longer holds it, the agent says
//! so and starts afresh.
//!
//! An agent can also move between conversations while it runs: `conversations` lists what the
//! agent's store holds for its directory, and `switch_conversation` opens a fresh one or reopens a
//! past one in a new agent process, which replaces the one it ran. Either empties the transcript
//! and bumps `conversation_changes`, which makes every attached client re-attach and take the new
//! transcript whole. Both are refused while a turn is running or a message is queued.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use wheel_proto::{
    AgentFooter, AgentPermissions, BackgroundTask, ConfigKind, ConfigOption, ContextUse, ConversationInfo, PlanItem, ServerMsg,
    AgentEvent, AgentState, StampedEvent, ToolContent,
};

use crate::driver::{self, DriverHandle, DriverEvent, DriverInput, Conversation, Launch};
use crate::task_output::TaskOutputs;
use crate::checkout;
use crate::claude::{self, History, Said};
use crate::perms::Perms;
use crate::resume::Harness;

/// What an agent's permission request shows a person.
struct PermAsk {
    title: String,
    options: Vec<wheel_proto::PermOption>,
    tool_call: Option<String>,
    why: wheel_proto::PermWhy,
}

/// Events kept for clients that attach later; the oldest go first.
pub(crate) const TRANSCRIPT_CAP: usize = 2000;

/// Bytes of text the stored transcript may hold, counted by `event_bytes`; the oldest events go
/// first. Tool calls carry whole-file diffs, so the event count alone does not bound the memory
/// or what every attach replays. Live events are never trimmed. The newest event stays even when
/// it alone is over the budget, unless it is a reply or thought: that loses the start of its text
/// instead, behind `TEXT_TRUNCATED`.
const TRANSCRIPT_BYTES: usize = 4 * 1024 * 1024;

/// What a reply or thought starts with once its beginning has been cut to fit the byte budget.
const TEXT_TRUNCATED: &str = "[earlier text truncated]\n";

/// An agent pane whose agent stops this many times in a row before it is ready gives up. With the
/// restart backoff that is about 15 seconds after the first failure.
const AGENT_TRIES: u32 = 5;

/// How an agent's program is started again after it stops. The defaults are the product's;
/// tests shorten the waits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Restart {
    /// Stops in a row before ready after which an agent pane's agent gives up.
    pub tries: u32,
    /// The wait before the first restart; it doubles up to `backoff_max`.
    pub backoff: Duration,
    pub backoff_max: Duration,
    /// A run that lasted longer than this starts the backoff over.
    pub steady: Duration,
}

impl Default for Restart {
    fn default() -> Self {
        Restart {
            tries: AGENT_TRIES,
            backoff: Duration::from_secs(1),
            backoff_max: Duration::from_secs(30),
            steady: Duration::from_secs(60),
        }
    }
}

/// What one event does to a stored transcript whose last event is the one [`fold_event`] got.
pub(crate) enum Fold {
    /// It was merged into the last event, whose text changed by this many bytes.
    Merged(isize),
    /// It changes nothing kept.
    Dropped,
    /// It is a new event at the end.
    Append,
}

/// How the stored transcript takes `event` after `last`: a chunk of a reply or a thought merges
/// into the chunk before it, and a revision rewrites the end of the reply or thought it follows
/// and is not kept. The agent's own transcript and the `wheel.agent.transcript` feed both fold
/// with this.
pub(crate) fn fold_event(last: Option<&mut AgentEvent>, event: &AgentEvent) -> Fold {
    match (last, event) {
        (Some(AgentEvent::Text { text: last }), AgentEvent::Text { text })
        | (Some(AgentEvent::Thought { text: last }), AgentEvent::Thought { text }) => {
            last.push_str(text);
            Fold::Merged(text.len() as isize)
        }
        (
            Some(AgentEvent::Text { text: last }),
            AgentEvent::TextRevised { streamed, text },
        )
        | (
            Some(AgentEvent::Thought { text: last }),
            AgentEvent::ThoughtRevised { streamed, text },
        ) => {
            if !last.ends_with(streamed.as_str()) {
                return Fold::Dropped;
            }
            last.truncate(last.len() - streamed.len());
            last.push_str(text);
            Fold::Merged(text.len() as isize - streamed.len() as isize)
        }
        (_, AgentEvent::TextRevised { .. } | AgentEvent::ThoughtRevised { .. }) => Fold::Dropped,
        _ => Fold::Append,
    }
}

/// How an agent's start came out: unset until its agent is first ready, the agent gives up,
/// or it ends.
type Started = Option<Result<(), String>>;

/// What a client sees on attach, taken at one instant.
pub struct AgentAttachment {
    pub state: AgentState,
    pub events: Vec<StampedEvent>,
    pub config: Vec<ConfigOption>,
    pub context: Option<ContextUse>,
    pub rx: broadcast::Receiver<StampedEvent>,
}

/// Where a conversation switch puts the agent.
#[derive(Clone, Debug)]
pub enum SwitchTo {
    /// A fresh conversation.
    New,
    /// A past conversation of the agent's store, by id.
    Resume(String),
    /// A copy of the agent's own conversation cut to its first `n` turns; the original stays in
    /// the store.
    Rewind(usize),
}

enum Cmd {
    Prompt {
        turn: u64,
        text: String,
    },
    /// Stop `turn` if it is still the one running; a cancel for a turn that already ended is
    /// dropped, never applied to the next.
    Cancel {
        turn: u64,
    },
    /// Stop the turn the agent started itself, if it is still running.
    CancelSelfStarted,
    /// Messages taken back before their turn started; the runner drops them from its own queue and
    /// shows the queue's new length.
    Retract {
        turns: Vec<u64>,
    },
    /// A reload of the agent's pane waits in the queue as `turn` ([`Agent::hold_or_queue_reload`]).
    Reload {
        turn: u64,
    },
    /// Run the queued message of `turn` now: the turn running is interrupted and the message goes
    /// first.
    SendNow {
        turn: u64,
    },
    /// Change one config option. The agent answers with the whole new list, so the reply says only
    /// whether it took it; the values reach clients as a `agent_config` broadcast.
    SetConfig {
        config: String,
        value: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Stop the running background task `task`.
    StopTask {
        task: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Put the agent in another conversation: a fresh one, or the past one `load` names. Only
    /// read between turns, so the conversation never changes under a running prompt.
    Switch {
        load: SwitchTo,
        reply: oneshot::Sender<Result<String, String>>,
    },
}

struct Inner {
    /// The messages of the running turn, by turn: its prompt and those it took in since.
    prompts: Vec<(u64, String)>,
    /// What was given to the agent process of the running turn's and the waiting messages.
    handed: HashMap<u64, Handed>,
    /// What the last wheeld left unfinished, until the first agent process is ready.
    carried: Option<Carried>,
    /// wheeld is stopping and has saved the unfinished messages, so no other is taken.
    stopping: bool,
    /// The conversation so far, capped at `TRANSCRIPT_CAP`.
    events: VecDeque<StampedEvent>,
    /// `event_bytes` summed over `events`.
    event_bytes: usize,
    /// The `user` events of messages whose turn has not started, in turn order. Kept apart from
    /// `events` so the cap never drops a message that is still waiting to run.
    queued: VecDeque<StampedEvent>,
    /// The turn the agent is working on, from its `turn_start` until its end.
    running: Option<u64>,
    /// Whether the running turn has produced an event yet (anything after its `turn_start`). Until
    /// it has, the person can take the message back.
    answered: bool,
    /// The agent is in a turn it started itself, which has no `running` turn of wheel's.
    self_started: bool,
    /// What the status line under the composer shows besides the context and controls. Its task
    /// counts are the agent's own, as it last counted them: the agent is working on while either
    /// is above zero, whatever its turn state, and a new agent process starts them at zero.
    footer: AgentFooter,
    /// The running turn whose message was taken back after it started: it is being interrupted, its
    /// remaining events are dropped, and it ends without a `turn_end`.
    unsent: Option<u64>,
    state: AgentState,
    /// What the agent is doing now, in one line (`working_note`), as the pane status carries it.
    note: Option<Note>,
    /// The controls the running agent offers, as it last named them. Empty until an agent opens;
    /// a new agent process replaces the list wholesale, since the options are the agent's, not the
    /// conversation's.
    config: Vec<ConfigOption>,
    /// A conversation change asked for and not yet answered. Lives here rather than beside the
    /// agent's other flags so it is read and set under the one lock `send` takes, and so two
    /// switches cannot both believe they are the only one in flight.
    switching: bool,
    /// A status the person is told about this agent — a conversation that would not reopen —
    /// held for as long as it is up. Never a transcript event and never saved: a client draws it
    /// and the person dismisses it, a conversation change clears it, and a daemon restart forgets it.
    notice: Option<String>,
    /// What the conversation is called: the first message it was given, cut to one line. Held
    /// here so every client shows the same; cleared when the agent moves to another conversation
    /// and taken again from a resumed conversation's first message.
    title: Option<String>,
    /// How full the conversation's context window is, as the agent last reported it. Unset until
    /// it reports one, and again when the agent moves to another conversation. Saved with the
    /// pane so a restart shows it before the agent speaks.
    context: Option<ContextUse>,
    /// The slash commands the agent listed when its process started; none before it has.
    commands: Option<Vec<String>>,
    /// The waiting reload's turn and what tells its asker the turn came: at most one waits.
    reload: Option<(u64, oneshot::Sender<Vec<String>>)>,
}

pub struct Agent {
    pub name: String,
    inner: Mutex<Inner>,
    tx: broadcast::Sender<StampedEvent>,
    cmds: mpsc::UnboundedSender<Cmd>,
    next_turn: AtomicU64,
    /// Daemon-wide events, for state changes every client should see.
    global: broadcast::Sender<ServerMsg>,
    /// Runs the agent process; aborting it kills the process.
    runner: Mutex<Option<JoinHandle<()>>>,
    /// Set by `stop`, before it withdraws the agent's permission requests.
    stopped: AtomicBool,
    /// The pid of the agent process now running, 0 before the first one starts.
    agent_pid: AtomicU32,
    /// The background tasks as the driver last named them, before their output fills them.
    tasks: Mutex<Vec<BackgroundTask>>,
    /// The running tasks' output: watched files and streamed text.
    outputs: Mutex<TaskOutputs>,
    /// The tasks that have ended, and ends heard for tasks still running.
    ended: Mutex<EndedTasks>,
    /// Says a task's output changed; the footer is sent again at most once a second.
    output_ping: mpsc::UnboundedSender<()>,
    /// The agent's id for this conversation, once it has one.
    conversation_id: Mutex<Option<String>>,
    /// Set until the first agent process decides whether a restored agent resumes.
    restored: AtomicBool,
    /// What `AgentConfig::fork` still has to do: the conversation to copy and through how many turns.
    fork: Mutex<Option<(String, usize)>>,
    /// The conversation id the owner should save so the next start reloads it: one the agent holds
    /// on disk. It writes a conversation out when the first prompt reaches it, so a conversation
    /// that never took a turn cannot be loaded again, and saving its id would make the next start
    /// fail to reopen it.
    saved_id: Mutex<Option<String>>,
    /// The steps changed since the pane last saved them.
    steps_unsaved: AtomicBool,
    on_message: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Set when a saved conversation failed to load: the id stays saved, and the new conversation
    /// the agent works in meanwhile does not replace it until a switch.
    held: AtomicBool,
    /// Set when the running agent process reaches ready, so the runner tells a failed start from
    /// a crash.
    ready_this_run: AtomicBool,
    started: watch::Sender<Started>,
    /// Bumped whenever the agent moves to another conversation, so every attached client
    /// re-attaches and takes the new transcript whole — the same resync a client that fell behind
    /// does.
    conversation: watch::Sender<u64>,
    /// Where the agent runs, and the config directory it runs with, which together name the
    /// store its conversations are read from.
    cwd: PathBuf,
    home: Option<PathBuf>,
    harness: Harness,
    models_file: Option<PathBuf>,
    /// The agent's program with its own arguments and the environment it runs in, which its voice
    /// agent runs with too (ADR-0059).
    command: String,
    env: Vec<(String, String)>,
    /// What the next process starts with: the model the agent was started with, then each one
    /// picked while it ran. None runs the agent's own default.
    launch_model: Mutex<Option<String>>,
    /// The permission mode and sandbox the next agent process starts with: the ones the agent
    /// was configured with, the mode moved to whatever the last process was in.
    permissions: Mutex<AgentPermissions>,
    /// Set while voice mode talks to this agent: each turn carries the voice line (ADR-0055). Every
    /// process this agent starts reads the same flag, so a restart or another conversation keeps it.
    voice: Arc<crate::driver::VoiceContext>,
}

/// What an agent calls with the command when a build or test it ran fails.
pub type OnBuildFailed = Arc<dyn Fn(&str) + Send + Sync>;
/// Called with the path of each file a finished tool call of the agent wrote.
pub type OnFileWritten = Arc<dyn Fn(&str) + Send + Sync>;

/// How an agent's program is started.
#[derive(Clone)]
pub struct AgentConfig {
    /// Which program `command` is.
    pub agent: Harness,
    /// The agent's program, e.g. `claude`, with any arguments of its own.
    pub command: String,
    pub cwd: PathBuf,
    /// The configuration directory the agent runs with (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`), when
    /// it is not the agent's own default: a conversation Claude Code kept somewhere else is found there.
    pub home: Option<PathBuf>,
    /// Appended to the agent's system prompt: how to use Wheel (`crate::brief`). None leaves the
    /// agent's prompt as its configuration makes it.
    pub brief: Option<String>,
    /// Added to the agent process's environment: where `wheel` reaches the daemon, and the pane.
    pub env: Vec<(String, String)>,
    /// The agent comes back from a saved layout: its first agent process resumes
    /// `conversation`, the pane's saved conversation, and its history becomes the transcript.
    pub restored: bool,
    pub conversation: Option<String>,
    /// The agent starts as a copy of this conversation, through this many turns: its first
    /// process forks it, and the id that process reports for the copy is the agent's conversation.
    /// Cleared once a process is ready, so a start that fails forks again rather than opening
    /// a new conversation.
    pub fork: Option<(String, usize)>,
    /// Called each time the agent's saved state changes — a new conversation id worth saving, or
    /// a new context use — so its pane saves it.
    pub on_saved: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Called each time a message is queued, so the layout keeps it.
    pub on_message: Option<Arc<dyn Fn() + Send + Sync>>,
    pub carried: Carried,
    /// The context use saved with the agent, shown until the agent reports a fresh one. Only
    /// read for a restored agent that resumes its conversation.
    pub context: Option<ContextUse>,
    /// The steps saved with the agent, read as `context` is.
    pub steps: Vec<PlanItem>,
    pub restart: Restart,
    /// The model the agent starts on, in the agent's own words; None leaves its own default.
    pub model: Option<String>,
    /// The permission mode and Codex sandbox the agent's first process starts with.
    pub permissions: AgentPermissions,
    /// Called with the command when a build or test command the agent ran fails
    /// ([`build_command`]), for the event hooks (`crate::hooks`).
    pub on_build_failed: Option<OnBuildFailed>,
    /// Called with each file a tool call of the agent wrote, once the call finishes
    /// ([`Agent::written_files`]), for the artifacts' history (`crate::authorship`).
    pub on_file_written: Option<OnFileWritten>,
    /// The upload directory, made before the agent starts ([`Launch::uploads`]).
    pub uploads: Option<PathBuf>,
    /// Where the program's model list is kept, so Settings offers it with no agent running.
    pub models_file: Option<PathBuf>,
}

/// A message the agent has not finished with, as the layout file keeps it across a restart.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Unfinished {
    text: String,
    /// Its turn had begun.
    started: bool,
    /// Set once it was given to the agent process, which may then have saved it.
    handed: Option<Handed>,
}

/// The handoffs of one message to an agent process.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Handed {
    /// One id per handoff; a harness that takes ids stored the message under one of them.
    ids: Vec<String>,
    /// When it was first handed over, in Unix milliseconds.
    at_ms: u64,
}

/// Which of `messages` the history that holds `said` saved: one of its ids is there, or, for a
/// harness that stores no id, a message stored since it was handed over, each counted once.
fn saved_of(messages: &[Unfinished], said: &[Said]) -> Vec<bool> {
    let mut taken = vec![false; said.len()];
    messages
        .iter()
        .map(|message| {
            let Some(handed) = &message.handed else {
                return false;
            };
            let at = said.iter().zip(&taken).position(|(said, taken)| match said {
                Said::Id(id) => handed.ids.contains(id),
                Said::At(at) => !taken && *at >= handed.at_ms,
            });
            at.inspect(|&at| taken[at] = true).is_some()
        })
        .collect()
}

/// What a restored agent takes over from the last wheeld.
#[derive(Clone, Default)]
pub struct Carried {
    pub messages: Vec<Unfinished>,
    /// Told first, when the conversation comes back holding the turn that stopped.
    pub turn_ended: Option<String>,
    /// The turns `messages` are queued under, in the same order.
    turns: Vec<u64>,
}

impl Carried {
    pub fn new(messages: Vec<Unfinished>, turn_ended: Option<String>) -> Self {
        Carried { messages, turn_ended, turns: Vec::new() }
    }
}

/// What waits in the queue under a turn: a message for the agent, or a reload of its pane.
enum Waiting {
    Prompt(String),
    Reload,
}

/// Messages waiting for a turn. Lives outside any one agent process, so a restart keeps them.
type Queue = VecDeque<(u64, Waiting)>;

/// What [`Agent::hold_or_queue_reload`] did: the agent was free and is held for the reload now, or
/// the reload waits in its queue as `turn`, and `reached` gives the texts of the messages queued
/// behind it once its turn comes, with the agent then held as `Now` holds it
/// ([`Agent::adopt_reload_hold`]). A reload taken back drops the sender, so `reached` fails.
pub enum ReloadTurn<'a> {
    Now(Handoff<'a>),
    Queued {
        turn: u64,
        reached: oneshot::Receiver<Vec<String>>,
    },
}

/// Whether `event` waits in the queue as `turn`: a message's `user` event or a reload.
fn waits_as(event: &AgentEvent, turn: u64) -> bool {
    matches!(event, AgentEvent::User { turn: t, .. } | AgentEvent::Reload { turn: t, .. } if *t == turn)
}

/// Messages handed to an agent that takes input mid-turn, which it has not taken in yet. They are
/// still queued as far as a client can tell.
type Steered = Vec<(u64, String)>;

/// Holds an agent's `switching` flag for as long as one conversation change is in flight, and
/// clears it however that change ends — answered, refused, or its caller dropped.
pub struct Switching<'a>(&'a Agent);

/// Holds an agent in `AgentState::Switching` while its conversation is handed to another
/// program. Dropping it puts the previous state back unless the agent was stopped meanwhile.
pub struct Handoff<'a> {
    switching: Switching<'a>,
    previous: AgentState,
}

impl Drop for Switching<'_> {
    fn drop(&mut self) {
        self.0.inner.lock().unwrap().switching = false;
    }
}

impl Drop for Handoff<'_> {
    fn drop(&mut self) {
        let agent = self.switching.0;
        // Only while nothing else has moved the state on: an agent that died during the hold
        // is `Failed`, and the snapshot taken before it would hide that.
        let still_switching = agent.state() == AgentState::Switching;
        if still_switching && !agent.stopped.load(Ordering::SeqCst) {
            agent.set_state(self.previous.clone());
        }
    }
}

/// Why no agent is there to answer a command, or `None` when one is.
fn without_agent(state: &AgentState) -> Option<String> {
    match state {
        AgentState::Ready | AgentState::Busy { .. } => None,
        AgentState::Starting => Some("is still starting".to_string()),
        AgentState::Switching => Some("is switching to the terminal view".to_string()),
        AgentState::Failed { message } => {
            Some(format!("is failed (its agent stopped): {message}"))
        }
        AgentState::GaveUp { tries, message } => {
            Some(format!("gave up after {tries} tries: {message}"))
        }
        AgentState::Unknown(_) => Some(format!("is {}", state.phase())),
    }
}

impl Agent {
    /// Start the agent's program, restarting it whenever it stops, until `stop`. `pane` names
    /// the agent pane that owns an agent, for the log.
    pub fn start(
        name: String,
        pane: Option<String>,
        config: AgentConfig,
        perms: Arc<Perms>,
        global: broadcast::Sender<ServerMsg>,
    ) -> Arc<Agent> {
        let (cmds, mut cmd_rx) = mpsc::unbounded_channel();
        let (tx, _) = broadcast::channel(4096);
        let (output_ping, output_pings) = mpsc::unbounded_channel();
        let agent = Arc::new(Agent {
            name,
            inner: Mutex::new(Inner {
                events: VecDeque::new(),
                event_bytes: 0,
                queued: VecDeque::new(),
                prompts: Vec::new(),
                handed: HashMap::new(),
                carried: None,
                stopping: false,
                running: None,
                answered: false,
                self_started: false,
                footer: AgentFooter {
                    directory: config.cwd.display().to_string(),
                    home: config.home.as_ref().map(|h| h.display().to_string()),
                    steps: if config.restored { config.steps.clone() } else { Vec::new() },
                    ..AgentFooter::default()
                },
                unsent: None,
                state: AgentState::Starting,
                note: None,
                config: Vec::new(),
                switching: false,
                notice: None,
                title: None,
                commands: None,
                reload: None,
                context: config.context.filter(|_| config.restored),
            }),
            tx,
            cmds,
            next_turn: AtomicU64::new(1),
            global,
            runner: Mutex::new(None),
            stopped: AtomicBool::new(false),
            agent_pid: AtomicU32::new(0),
            tasks: Mutex::new(Vec::new()),
            outputs: Mutex::new(TaskOutputs::default()),
            ended: Mutex::new(EndedTasks::default()),
            output_ping: output_ping.clone(),
            conversation_id: Mutex::new(config.conversation.clone()),
            restored: AtomicBool::new(config.restored || config.fork.is_some()),
            fork: Mutex::new(config.fork.clone()),
            saved_id: Mutex::new(config.conversation.clone()),
            steps_unsaved: AtomicBool::new(false),
            held: AtomicBool::new(false),
            ready_this_run: AtomicBool::new(false),
            started: watch::Sender::new(None),
            conversation: watch::Sender::new(0),
            cwd: config.cwd.clone(),
            home: config.home.clone(),
            harness: config.agent,
            models_file: config.models_file.clone(),
            command: config.command.clone(),
            env: config.env.clone(),
            launch_model: Mutex::new(config.model.clone()),
            permissions: Mutex::new(config.permissions.clone()),
            on_message: config.on_message.clone(),
            voice: Arc::default(),
        });
        agent.pump_task_output(output_pings);
        agent.queue_carried(config.carried.clone());
        let run = agent.clone();
        let pane = pane.unwrap_or_else(|| "-".into());
        let runner = tokio::spawn(async move {
            let mut queue = Queue::new();
            let mut steered = Steered::new();
            // Steered messages the running turn took in, which end with it, kept here so a process
            // that dies mid-turn still ends them.
            let mut merged: Vec<u64> = Vec::new();
            let restart = config.restart;
            let mut backoff = restart.backoff;
            let name = run.name.clone();
            // Agent processes in a row that stopped before they were ready.
            let mut failures = 0;
            loop {
                run.set_state(AgentState::Starting);
                let started = tokio::time::Instant::now();
                tracing::info!(agent = %name, %pane, command = %config.command, cwd = %config.cwd.display(), "agent spawned");
                let result = run
                    .clone()
                    .run(&config, perms.clone(), &mut cmd_rx, &mut queue, &mut steered, &mut merged)
                    .await;
                perms.drop_agent(&name);
                run.end_merged(&mut merged, "cancelled");
                // Background tasks die with the process that ran them.
                run.set_tasks(Vec::new());
                // A turn the agent was on when it stopped never ends; it is not running any more.
                {
                    let mut inner = run.inner.lock().unwrap();
                    inner.running = None;
                    inner.unsent = None;
                }
                let (message, refused) = match result {
                    Ok(()) => {
                        tracing::info!(agent = %name, "agent program exited");
                        ("the agent exited".to_string(), false)
                    }
                    Err(Stop::Crashed(e)) => {
                        tracing::error!(agent = %name, error = %e, "agent failed");
                        (e, false)
                    }
                    Err(Stop::Refused(e)) => {
                        tracing::error!(agent = %name, error = %e, "agent refused its start");
                        (e, true)
                    }
                };
                failures = if run.ready_this_run.swap(false, Ordering::SeqCst) {
                    0
                } else {
                    failures + 1
                };
                // A refusal would come back on every restart, so it ends the start at once.
                if refused || failures >= restart.tries {
                    tracing::error!(agent = %name, %pane, tries = failures, error = %message, "agent gave up");
                    let gave_up = if refused {
                        message.clone()
                    } else {
                        format!("gave up after {failures} tries: {message}")
                    };
                    // Nothing will run the messages still waiting; a client attaching later sees
                    // them gone, not queued forever.
                    let mut inner = run.inner.lock().unwrap();
                    inner.queued.clear();
                    inner.reload = None;
                    inner.unsent = None;
                    drop(inner);
                    run.push(AgentEvent::Error {
                        turn: None,
                        message: gave_up.clone(),
                    });
                    run.set_state(AgentState::GaveUp {
                        tries: failures,
                        message,
                    });
                    run.settle(Err(gave_up));
                    // Returning drops the command channel, so a later send says the agent is
                    // not running.
                    return;
                }
                run.push(AgentEvent::Error {
                    turn: None,
                    message: format!("{message}; restarting it"),
                });
                run.set_state(AgentState::Failed { message });
                if started.elapsed() > restart.steady {
                    backoff = restart.backoff;
                }
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(restart.backoff_max);
            }
        });
        *agent.runner.lock().unwrap() = Some(runner);
        agent
    }

    /// End the agent for good: kill its agent and withdraw its permission requests. Clients
    /// attached to it see an `error` with no turn, then their stream ends.
    pub fn stop(&self, perms: &Perms) {
        drop(self.halt(perms, true));
    }

    /// [`Agent::stop`], returning once the agent's process group has been killed, so another
    /// program can open the conversation without the two writing its store at once. The runner
    /// holds the process and kills its group when dropped, which the abort does. Attached clients
    /// are not sent the `agent ended` error: the conversation moves to the terminal, it does not end.
    pub async fn stop_and_wait(&self, perms: &Perms) {
        if let Some(runner) = self.halt(perms, false) {
            let _ = runner.await;
        }
        tracing::info!(agent = %self.name, "agent process gone");
    }

    /// `announce` pushes the `agent ended` error to attached clients; without it the agent
    /// goes `Failed` instead, and the pane's next view replaces it.
    fn halt(&self, perms: &Perms, announce: bool) -> Option<JoinHandle<()>> {
        self.stopped.store(true, Ordering::SeqCst);
        // A reload waiting in the queue goes with the agent; its asker is told.
        self.inner.lock().unwrap().reload = None;
        let runner = self.runner.lock().unwrap().take();
        if let Some(runner) = &runner {
            runner.abort();
        }
        perms.drop_agent(&self.name);
        if announce {
            self.push(AgentEvent::Error {
                turn: None,
                message: wheel_proto::AGENT_ENDED.into(),
            });
        } else {
            // The handoff's `Switching` must not outlive the agent if the switch then fails.
            self.set_state(AgentState::Failed {
                message: wheel_proto::AGENT_ENDED.into(),
            });
        }
        self.settle(Err(wheel_proto::AGENT_ENDED.into()));
        tracing::info!(agent = %self.name, announce, "agent ended");
        runner
    }

    /// Hold the agent between turns while its conversation is handed to another program: refused
    /// while a turn runs or a message waits, and every message sent while held is refused, as during
    /// a conversation change. The hold lasts until the guard drops.
    pub fn hold_for_handoff(&self) -> Result<Handoff<'_>, String> {
        let inner = self.inner.lock().unwrap();
        if inner.switching {
            return Err(format!(
                "agent {} is changing conversation; try again once that is done",
                self.name
            ));
        }
        if inner.running.is_some() || !inner.queued.is_empty() {
            return Err(format!(
                "agent {} is working on a turn; try again once it ends, or cancel it",
                self.name
            ));
        }
        if inner.state == AgentState::Starting {
            return Err(format!(
                "agent {} is still starting; try again once it is ready",
                self.name
            ));
        }
        Ok(self.hold_locked(inner))
    }

    /// Hold the agent for a reload of its pane: at once when it is between turns with nothing
    /// queued, as [`Agent::hold_for_handoff`] holds it, else by queueing the reload behind the turn
    /// running and the messages waiting. `text` is what clients show for the queued reload.
    /// Refused while the agent changes conversation or starts, and while another reload waits.
    pub fn hold_or_queue_reload(&self, text: String) -> Result<ReloadTurn<'_>, String> {
        let mut inner = self.inner.lock().unwrap();
        if inner.switching {
            return Err(format!(
                "agent {} is changing conversation; try again once that is done",
                self.name
            ));
        }
        if inner.state == AgentState::Starting {
            return Err(format!(
                "agent {} is still starting; try again once it is ready",
                self.name
            ));
        }
        if let Some((waiting, _)) = &inner.reload {
            return Err(format!(
                "agent {} has a reload waiting as turn {waiting}; take it back (wheel agent unsend {} {waiting}) first",
                self.name, self.name
            ));
        }
        if inner.running.is_none() && inner.queued.is_empty() && !inner.self_started {
            return Ok(ReloadTurn::Now(self.hold_locked(inner)));
        }
        let turn = self.next_turn.fetch_add(1, Ordering::SeqCst);
        self.cmds
            .send(Cmd::Reload { turn })
            .map_err(|_| format!("agent {} is not running", self.name))?;
        let (reach, reached) = oneshot::channel();
        inner.reload = Some((turn, reach));
        let event = StampedEvent::now(AgentEvent::Reload { turn, text });
        inner.queued.push_back(event.clone());
        let _ = self.tx.send(event);
        tracing::info!(agent = %self.name, turn, "reload queued");
        Ok(ReloadTurn::Queued { turn, reached })
    }

    /// The hold a queued reload's turn put on the agent ([`ReloadTurn::Queued`]), to drop once the
    /// reload is done or has failed, as the hold `ReloadTurn::Now` gives is dropped.
    pub fn adopt_reload_hold(&self) -> Handoff<'_> {
        Handoff {
            switching: Switching(self),
            previous: AgentState::Ready,
        }
    }

    /// Mark the agent as held between turns and say so to every client.
    fn hold_locked(&self, mut inner: std::sync::MutexGuard<'_, Inner>) -> Handoff<'_> {
        inner.switching = true;
        let previous = inner.state.clone();
        drop(inner);
        self.set_state(AgentState::Switching);
        Handoff {
            switching: Switching(self),
            previous,
        }
    }

    /// The runner reached the queued reload of `turn`: it leaves the queue with every message
    /// still in it (those behind it, and those ahead of it when `agent_send_now` moved it to the
    /// front), the agent is held as for a handoff, and the reload's asker is given those messages'
    /// texts, in queue order, to send to the agent it starts (or back to this one when the reload
    /// fails).
    /// Returns false, holding nothing, when the reload was taken back or its asker is gone; the
    /// messages behind it then stay queued.
    fn reach_reload(&self, turn: u64) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let Some(at) = inner.queued.iter().position(|e| waits_as(&e.event, turn)) else {
            return false;
        };
        let reach = match inner.reload.take() {
            Some((waiting, reach)) if waiting == turn && !reach.is_closed() => reach,
            other => {
                // Not this reload's sender: put it back. A closed one belongs to nobody.
                inner.reload = other.filter(|(waiting, reach)| *waiting != turn && !reach.is_closed());
                inner.queued.remove(at);
                self.retracted_locked(&mut inner, &[turn]);
                tracing::warn!(agent = %self.name, turn, "queued reload reached with nobody waiting on it");
                return false;
            }
        };
        inner.queued.remove(at);
        // The runner's own queue is cleared with this one, so nothing is left only on screen.
        let rest: Vec<StampedEvent> = inner.queued.drain(..).collect();
        let mut turns = vec![turn];
        let mut texts = Vec::new();
        for e in rest {
            if let AgentEvent::User { turn, text } = e.event {
                turns.push(turn);
                texts.push(text);
            }
        }
        inner.switching = true;
        self.retracted_locked(&mut inner, &turns);
        drop(inner);
        self.set_state(AgentState::Switching);
        tracing::info!(agent = %self.name, turn, behind = texts.len(), "queued reload reached");
        if let Err(texts) = reach.send(texts) {
            // Its asker went between the check and now: let the agent go on with the messages.
            self.inner.lock().unwrap().switching = false;
            self.set_state(AgentState::Ready);
            for text in texts {
                let _ = self.send(text);
            }
        }
        true
    }

    /// Record how the start came out; only the first outcome counts.
    fn settle(&self, outcome: Result<(), String>) {
        self.started.send_if_modified(|started| {
            let first = started.is_none();
            if first {
                *started = Some(outcome);
            }
            first
        });
    }

    /// Wait until the agent is first ready (`Ok`), or the agent gives up or ends (`Err` with
    /// why).
    pub async fn started(&self) -> Result<(), String> {
        let mut rx = self.started.subscribe();
        // The agent holds the sender, so the channel cannot close while `self` lives.
        let outcome = rx
            .wait_for(Option::is_some)
            .await
            .map_err(|e| e.to_string())?;
        outcome.clone().unwrap_or(Ok(()))
    }

    /// Queue a message and show it to every client at once; returns the turn id its events will
    /// carry. The turn id, the queue and the `user` event are ordered under one lock, so `user`
    /// events appear in the order their turns will run and always before their `turn_start`.
    pub fn send(&self, text: String) -> Result<u64, String> {
        let mut inner = self.inner.lock().unwrap();
        if inner.stopping {
            return Err("wheeld is restarting; send it again once it is back".into());
        }
        // A message written while the agent is moving to another conversation was written for
        // the one on screen. Queueing it would show it under that conversation and then run it in
        // the next one, so it is refused and the person still has their text.
        if inner.switching {
            return Err(format!(
                "agent {} is changing conversation; send it again once that is done",
                self.name
            ));
        }
        match &inner.state {
            AgentState::GaveUp { tries, message } => {
                return Err(format!(
                    "agent {} is gave_up after {tries} tries and takes no messages: {message}",
                    self.name
                ))
            }
            AgentState::Failed { message } => {
                return Err(format!(
                    "agent {} is failed (its agent stopped) and takes no messages until it is ready again: {message}",
                    self.name
                ))
            }
            _ => {}
        }
        let turn = self.next_turn.fetch_add(1, Ordering::SeqCst);
        self.cmds
            .send(Cmd::Prompt {
                turn,
                text: text.clone(),
            })
            .map_err(|_| format!("agent {} is not running", self.name))?;
        tracing::info!(agent = %self.name, turn, chars = text.len(), "prompt queued");
        if inner.title.is_none() {
            self.set_title_locked(&mut inner, title_of(&text));
        }
        let event = StampedEvent::now(AgentEvent::User { turn, text });
        inner.queued.push_back(event.clone());
        let _ = self.tx.send(event);
        drop(inner);
        if let Some(kept) = &self.on_message {
            kept();
        }
        Ok(turn)
    }

    /// Queue what the last wheeld left unfinished, ahead of anything sent to this one. The runner
    /// takes it up once ready ([`Agent::take_carried`]).
    fn queue_carried(&self, mut carried: Carried) {
        if carried.messages.is_empty() && carried.turn_ended.is_none() {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        for message in &carried.messages {
            let turn = self.next_turn.fetch_add(1, Ordering::SeqCst);
            carried.turns.push(turn);
            inner.queued.push_back(StampedEvent::now(AgentEvent::User { turn, text: message.text.clone() }));
        }
        inner.carried = Some(carried);
    }

    /// The conversation is open, holding its history when `resumed`: let go of the carried
    /// messages the harness saved, and return what is still to be sent, in order. A turn the
    /// history holds is answered with `turn_ended`; one it lacks is sent again as it was.
    fn take_carried(&self, said: Option<&[Said]>) -> Vec<(u64, String)> {
        let resumed = said.is_some();
        let mut inner = self.inner.lock().unwrap();
        let Some(carried) = inner.carried.take() else {
            return Vec::new();
        };
        let held = saved_of(&carried.messages, said.unwrap_or_default());
        let started = || carried.messages.iter().zip(&held).filter(|(m, _)| m.started);
        let turn_saved = resumed && (started().next().is_none() || started().any(|(_, held)| *held));
        let (mut send, mut saved) = (Vec::new(), Vec::new());
        for ((message, turn), held) in carried.messages.iter().zip(&carried.turns).zip(&held) {
            // One taken back while the agent started is no longer queued.
            if !inner.queued.iter().any(|e| waits_as(&e.event, *turn)) {
                continue;
            }
            if *held {
                saved.push(*turn);
            } else {
                send.push((*turn, message.text.clone()));
            }
        }
        inner.queued.retain(|e| !saved.iter().any(|turn| waits_as(&e.event, *turn)));
        self.retracted_locked(&mut inner, &saved);
        if inner.title.is_none() {
            let first = send.first().and_then(|(_, text)| title_of(text));
            self.set_title_locked(&mut inner, first);
        }
        tracing::info!(agent = %self.name, resumed, resent = send.len(), saved = saved.len(), "unfinished messages taken over");
        // Never a title: it is wheeld's own text.
        if let Some(text) = carried.turn_ended.filter(|_| turn_saved) {
            let turn = self.next_turn.fetch_add(1, Ordering::SeqCst);
            let event = StampedEvent::now(AgentEvent::User { turn, text: text.clone() });
            inner.queued.push_front(event.clone());
            let _ = self.tx.send(event);
            send.insert(0, (turn, text));
        }
        send
    }

    /// What a restart must not lose: the running turn's messages, then those waiting.
    pub fn unfinished(&self) -> Vec<Unfinished> {
        let inner = self.inner.lock().unwrap();
        let kept = |turn: u64, text: &str, started| Unfinished {
            text: text.to_string(),
            started,
            handed: inner.handed.get(&turn).cloned(),
        };
        let mut unfinished = Vec::new();
        let mut taken = Vec::new();
        if let Some(carried) = &inner.carried {
            unfinished.extend(carried.messages.iter().cloned());
            taken.extend(&carried.turns);
        } else if inner.running.is_some() && inner.unsent != inner.running {
            unfinished.extend(inner.prompts.iter().map(|(turn, text)| kept(*turn, text, true)));
        }
        for e in &inner.queued {
            let AgentEvent::User { turn, text } = &e.event else { continue };
            if !taken.contains(turn) {
                unfinished.push(kept(*turn, text, false));
            }
        }
        unfinished
    }

    /// The id to give the agent process the message of `turn` under, recorded first so the layout
    /// knows the agent may save it. None once wheeld is stopping and has saved the unfinished
    /// messages: a handoff the file lacks would be sent twice.
    fn hand_over(&self, turn: u64) -> Option<String> {
        let id = claude::new_conversation_id();
        let mut inner = self.inner.lock().unwrap();
        if inner.stopping {
            return None;
        }
        let at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        inner.handed.entry(turn).or_insert_with(|| Handed { ids: Vec::new(), at_ms }).ids.push(id.clone());
        drop(inner);
        if let Some(kept) = &self.on_message {
            kept();
        }
        Some(id)
    }

    /// Whether a restored agent has still to be told its turn ended.
    pub fn owes_turn_ended(&self) -> bool {
        self.inner.lock().unwrap().carried.as_ref().is_some_and(|c| c.turn_ended.is_some())
    }

    /// Take no more messages: wheeld is stopping and saves the unfinished ones next.
    pub fn refuse_messages(&self) {
        self.inner.lock().unwrap().stopping = true;
    }

    /// The runner took up `turn`: its `user` event joins the transcript, then `turn_start`.
    /// Returns false when the message was taken back while it waited, so the turn never starts.
    ///
    /// `merge` is a message the running turn took in: it joins the transcript with its own
    /// `turn_start` and leaves the running turn as it was.
    fn start_turn(&self, turn: u64, merge: bool) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let position = inner
            .queued
            .iter()
            .position(|e| matches!(e.event, AgentEvent::User { turn: t, .. } if t == turn));
        let Some(user) = position.and_then(|i| inner.queued.remove(i)) else {
            return false;
        };
        if let AgentEvent::User { text, .. } = &user.event {
            if !merge {
                inner.prompts.clear();
                let Inner { handed, queued, .. } = &mut *inner;
                handed.retain(|held, _| *held == turn || queued.iter().any(|e| waits_as(&e.event, *held)));
            }
            inner.prompts.push((turn, text.clone()));
        }
        Self::record(&mut inner, user);
        // A finished list stays only until the next message.
        if inner.footer.steps.iter().all(|s| s.status == "completed") {
            self.set_steps_locked(&mut inner, Vec::new());
        }
        if !merge {
            inner.running = Some(turn);
            inner.answered = false;
            inner.unsent = None;
        }
        self.push_locked(&mut inner, AgentEvent::TurnStart { turn });
        true
    }

    /// Whether the message or reload of `turn` is still waiting in the queue.
    fn is_queued(&self, turn: u64) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.queued.iter().any(|e| waits_as(&e.event, turn))
    }

    /// The running turn is ending: end the turns it took in too, each ahead of it, so every message
    /// shows as answered.
    fn end_merged(&self, merged: &mut Vec<u64>, stop_reason: &str) {
        let mut inner = self.inner.lock().unwrap();
        for turn in merged.drain(..).rev() {
            self.push_locked(
                &mut inner,
                AgentEvent::TurnEnd {
                    turn,
                    stop_reason: stop_reason.into(),
                },
            );
        }
    }

    /// The turn is over: `event` is its `turn_end`, or the `error` it failed with.
    fn end_turn(&self, event: AgentEvent) {
        let mut inner = self.inner.lock().unwrap();
        inner.running = None;
        self.push_locked(&mut inner, event);
    }

    /// Stop the turn in progress. Messages queued behind it still run; taking one of those back is
    /// `unsend`. Fails when no turn is running, so a caller knows the cancel did nothing.
    pub fn cancel(&self) -> Result<u64, String> {
        let inner = self.inner.lock().unwrap();
        let Some(turn) = inner.running else {
            if inner.self_started {
                tracing::info!(agent = %self.name, "cancel requested for the turn the agent started");
                self.cmds
                    .send(Cmd::CancelSelfStarted)
                    .map_err(|_| format!("agent {} is not running", self.name))?;
                return Ok(0);
            }
            return Err(format!("agent {} has no running turn to cancel", self.name));
        };
        tracing::info!(agent = %self.name, turn, "cancel requested");
        self.cmds
            .send(Cmd::Cancel { turn })
            .map_err(|_| format!("agent {} is not running", self.name))?;
        Ok(turn)
    }

    /// Run the queued message of `turn` at once, ahead of the rest of the queue: the turn running
    /// is interrupted, or for an agent that takes input mid-turn the message interrupts it.
    /// Fails when the message is not waiting.
    pub fn send_now(&self, turn: u64) -> Result<(), String> {
        if !self.is_queued(turn) {
            return Err(format!(
                "agent {} has no queued message for turn {turn}",
                self.name
            ));
        }
        self.cmds
            .send(Cmd::SendNow { turn })
            .map_err(|_| format!("agent {} is not running", self.name))
    }

    /// Take back the message of `turn` while the agent has not answered it. A queued message just
    /// leaves the queue. The running one is interrupted, and its `user` and `turn_start` events
    /// leave the transcript; the agent's remaining events for it are dropped. Every attached client
    /// is sent `retract`. Returns the message's text.
    pub fn unsend(&self, turn: u64) -> Result<String, String> {
        let mut inner = self.inner.lock().unwrap();
        let queued = inner.queued.iter().position(|e| waits_as(&e.event, turn));
        let text = if let Some(i) = queued {
            let text = match inner.queued.remove(i).map(|e| e.event) {
                Some(AgentEvent::User { text, .. }) => text,
                Some(AgentEvent::Reload { text, .. }) => {
                    // Dropping the sender tells the reload's asker it was taken back.
                    inner.reload = None;
                    text
                }
                _ => unreachable!("position matched a user or reload event"),
            };
            self.cmds
                .send(Cmd::Retract { turns: vec![turn] })
                .map_err(|_| format!("agent {} is not running", self.name))?;
            tracing::info!(agent = %self.name, turn, "queued message unsent");
            text
        } else if inner.running == Some(turn) && !inner.answered && inner.unsent.is_none() {
            self.cmds
                .send(Cmd::Cancel { turn })
                .map_err(|_| format!("agent {} is not running", self.name))?;
            let text = Self::remove_message_locked(&mut inner, turn);
            inner.unsent = Some(turn);
            tracing::info!(agent = %self.name, turn, "running message unsent before any event");
            text
        } else {
            return Err(format!(
                "agent {} has no unanswered message for turn {turn}",
                self.name
            ));
        };
        self.retracted_locked(&mut inner, &[turn]);
        Ok(text)
    }

    /// Take the message of `turn` and its `turn_start` out of the transcript; returns its text.
    fn remove_message_locked(inner: &mut Inner, turn: u64) -> String {
        let mut text = None;
        inner.events.retain(|e| match &e.event {
            AgentEvent::User { turn: t, text: body } if *t == turn => {
                text = Some(body.clone());
                false
            }
            AgentEvent::TurnStart { turn: t } => *t != turn,
            _ => true,
        });
        inner.event_bytes = inner.events.iter().map(|e| event_bytes(&e.event)).sum();
        text.unwrap_or_default()
    }

    /// The running turn ended with the agent keeping nothing of its message: the message leaves
    /// the transcript and every client is sent `retract`, so no one sees a message the agent never
    /// had.
    fn end_dropped(&self, turn: u64) {
        let mut inner = self.inner.lock().unwrap();
        inner.running = None;
        Self::remove_message_locked(&mut inner, turn);
        self.retracted_locked(&mut inner, &[turn]);
    }

    /// Take back every message still waiting in the queue; returns how many. The turn running is
    /// untouched.
    pub fn clear_queue(&self) -> Result<usize, String> {
        let mut inner = self.inner.lock().unwrap();
        let turns: Vec<u64> = inner
            .queued
            .iter()
            .filter_map(|e| match e.event {
                AgentEvent::User { turn, .. } | AgentEvent::Reload { turn, .. } => Some(turn),
                _ => None,
            })
            .collect();
        if turns.is_empty() {
            return Err(format!("agent {} has no queued messages", self.name));
        }
        inner.queued.clear();
        inner.reload = None;
        self.cmds
            .send(Cmd::Retract {
                turns: turns.clone(),
            })
            .map_err(|_| format!("agent {} is not running", self.name))?;
        tracing::info!(agent = %self.name, turns = ?turns, "queue cleared");
        self.retracted_locked(&mut inner, &turns);
        Ok(turns.len())
    }

    /// Tell every client the messages of `turns` are gone, and drop the title they alone gave the
    /// conversation.
    fn retracted_locked(&self, inner: &mut Inner, turns: &[u64]) {
        if let Some(carried) = &mut inner.carried {
            for turn in turns {
                if let Some(at) = carried.turns.iter().position(|t| t == turn) {
                    carried.turns.remove(at);
                    carried.messages.remove(at);
                }
            }
        }
        for &turn in turns {
            let _ = self
                .tx
                .send(StampedEvent::now(AgentEvent::Retract { turn }));
        }
        let any_message = inner
            .events
            .iter()
            .chain(&inner.queued)
            .any(|e| matches!(e.event, AgentEvent::User { .. }));
        if !any_message {
            self.set_title_locked(inner, None);
        }
    }

    /// Which program this agent runs.
    pub fn harness(&self) -> Harness {
        self.harness
    }

    /// The agent's id for this conversation, once it has one.
    pub fn conversation_id(&self) -> Option<String> {
        self.conversation_id.lock().unwrap().clone()
    }

    /// The conversation id to save so the next start reloads it, none while the conversation the
    /// agent is in is still empty.
    pub fn saved_conversation(&self) -> Option<String> {
        self.saved_id.lock().unwrap().clone()
    }

    /// Conversation `id` as the events a transcript holds, read from the agent's store without
    /// loading it: None when the store does not hold it. Its turns are numbered from 1, apart
    /// from the live transcript's. Only Claude Code's store is read this way.
    pub async fn conversation_history(&self, id: &str) -> Result<Option<Vec<StampedEvent>>, String> {
        if self.harness != Harness::Claude {
            return Err(format!("{} conversations cannot be read without loading them", self.harness.title()));
        }
        let home = self
            .home
            .clone()
            .or_else(|| self.harness.daemon_home())
            .ok_or("no home directory to find the agent's conversations in")?;
        let (cwd, id) = (self.cwd.clone(), id.to_string());
        let history = tokio::task::spawn_blocking(move || claude::history(&home, &cwd, &id))
            .await
            .map_err(|e| e.to_string())?;
        let mut turn = 0;
        Ok(history.map(|history| {
            history_events(history, || {
                turn += 1;
                turn
            })
            .into_iter()
            .map(StampedEvent::unstamped)
            .collect()
        }))
    }

    /// One page of the conversations the agent's store holds for this agent's directory, newest
    /// first, with the one the agent is in flagged, and whether older ones remain: at most `limit`
    /// of those last worked in before `before`. The store belongs to the directory rather than to
    /// wheel, so this lists whatever else ran the same harness there too.
    pub async fn conversations(&self, limit: Option<usize>, before: Option<(String, Option<String>)>) -> Result<(Vec<ConversationInfo>, bool), String> {
        let home = self
            .home
            .clone()
            .or_else(|| self.harness.daemon_home())
            .ok_or("no home directory to find the agent's conversations in")?;
        let (harness, cwd) = (self.harness, self.cwd.clone());
        let (mut listed, more) = tokio::task::spawn_blocking(move || {
            let before = before.as_ref().map(|(at, id)| (at.as_str(), id.as_deref()));
            match harness {
                Harness::Claude => claude::conversations(&home, &cwd, limit, before),
                Harness::Codex => crate::resume::codex_conversations(&home, &cwd.display().to_string(), limit, before),
                Harness::Pi => crate::resume::pi_conversations(
                    &home,
                    &cwd.display().to_string(),
                    std::env::var_os("PI_CODING_AGENT_SESSION_DIR").as_deref(),
                    limit,
                    before,
                ),
            }
        })
        .await
        .map_err(|e| e.to_string())?;
        // Read now rather than before the store was: a switch can land while a listing is in
        // flight, and the flag has to name the conversation the agent is in when the list is made.
        let current = self.conversation_id();
        for info in &mut listed {
            info.current = current.as_deref() == Some(info.id.as_str());
        }
        tracing::info!(agent = %self.name, cwd = %self.cwd.display(), listed = listed.len(), more, "conversations listed");
        Ok((listed, more))
    }

    /// Put the agent in a fresh conversation, or in the past one `load` names, and return the
    /// agent's id for it. The transcript becomes that conversation's and every attached client is
    /// sent it; a load the agent refuses leaves the agent where it was.
    pub async fn switch_conversation(&self, load: SwitchTo) -> Result<String, String> {
        let (reply, answer) = oneshot::channel();
        let switching = {
            // The runner reads commands only between turns, and reads nothing at all while its
            // queue has messages in it, so a switch sent now would sit unanswered until the queue
            // drained — and would land the queued messages in a conversation they were not
            // written for. Both are the same refusal.
            let mut inner = self.inner.lock().unwrap();
            // One at a time: two switches in flight together would each clear the other's flag,
            // and the second would replace the conversation the first had just reported.
            if inner.switching {
                return Err(format!(
                    "agent {} is already changing conversation",
                    self.name
                ));
            }
            if inner.running.is_some() || !inner.queued.is_empty() {
                return Err(format!(
                    "agent {} is working; cancel its turn first",
                    self.name
                ));
            }
            // An agent that is starting, failed or has given up has no conversation to change. The
            // command would otherwise wait in the channel and change it whenever some later agent
            // process came up, long after the caller was told nothing happened.
            let why = without_agent(&inner.state);
            if let Some(why) = why {
                return Err(format!(
                    "agent {} {why}, so it has no conversation to change",
                    self.name
                ));
            }
            // Set under the same lock `send` takes, so a message cannot slip in behind the checks
            // above. The guard clears it however this ends — a dropped future included, which
            // would otherwise leave the agent refusing every message from then on.
            inner.switching = true;
            // Let the lock go before the guard exists: the guard takes the same lock to clear the
            // flag, and a failed send below drops it right here.
            drop(inner);
            let switching = Switching(self);
            self.cmds
                .send(Cmd::Switch { load, reply })
                .map_err(|_| format!("agent {} is not running", self.name))?;
            switching
        };
        let switched = answer
            .await
            .map_err(|_| format!("agent {} stopped before it answered", self.name));
        drop(switching);
        switched?
    }

    /// Fires each time the agent moves to another conversation; a client's stream re-attaches on
    /// it. Subscribing marks the current conversation as seen, so a caller that subscribes before
    /// it reads the transcript cannot miss a change.
    pub fn conversation_changes(&self) -> watch::Receiver<u64> {
        self.conversation.subscribe()
    }

    /// The agent is now in conversation `id`, which the agent's store already holds when
    /// `on_disk`: remember it, let its owner save it, and send every attached client the
    /// transcript that goes with it.
    fn took_conversation(
        &self,
        id: &str,
        on_disk: bool,
        save: Option<&Arc<dyn Fn() + Send + Sync>>,
    ) {
        *self.conversation_id.lock().unwrap() = Some(id.to_string());
        *self.saved_id.lock().unwrap() = on_disk.then(|| id.to_string());
        self.held.store(false, Ordering::SeqCst);
        if let Some(save) = save {
            save();
        }
        self.conversation.send_modify(|n| *n += 1);
    }

    /// Drop the conversation so far; the agent is about to be in another one. Turn ids carry on
    /// climbing — every client matches turns by id, so none is ever reused.
    fn reset(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.events.clear();
        inner.event_bytes = 0;
        inner.unsent = None;
        self.set_title_locked(&mut inner, None);
        self.set_steps_locked(&mut inner, Vec::new());
        drop(inner);
        self.set_context(None);
        *self.ended.lock().unwrap() = EndedTasks::default();
        self.update_footer(|footer| footer.finished.clear());
    }

    /// What the conversation is called, once it has a first message.
    pub fn title(&self) -> Option<String> {
        self.inner.lock().unwrap().title.clone()
    }

    /// Store the title and tell every client, under the lock `attach` reads, for the reason
    /// `announce_config` gives.
    fn set_title_locked(&self, inner: &mut Inner, title: Option<String>) {
        if inner.title == title {
            return;
        }
        tracing::info!(agent = %self.name, title = title.as_deref().unwrap_or("-"), "conversation title");
        inner.title = title.clone();
        let _ = self.global.send(ServerMsg::AgentTitle {
            agent: self.name.clone(),
            title,
        });
    }

    /// Whether the agent is in a turn: one a message started, from its `turn_start` until its
    /// end, or one it started itself. Read under the lock that records the turn's end, so it never
    /// says a turn runs once its `turn_end` is out.
    pub fn in_turn(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.running.is_some() || inner.self_started
    }

    /// What the agent is doing now, in one line.
    pub fn note(&self) -> Option<Note> {
        self.inner.lock().unwrap().note.clone()
    }

    /// How many background tasks the agent has running.
    pub fn background(&self) -> u32 {
        self.tasks.lock().unwrap().len() as u32
    }

    /// What the status line under the composer shows besides the context and controls.
    pub fn footer(&self) -> AgentFooter {
        self.inner.lock().unwrap().footer.clone()
    }

    /// Set what the footer says about the machine and the login this agent runs under.
    pub(crate) fn set_footer_login(&self, user_home: Option<String>, profile: Option<String>, billing: Option<String>) {
        self.update_footer(|f| (f.user_home, f.profile, f.billing) = (user_home, profile, billing));
    }

    /// Set the items a plugin fills the footer with; none draws the built-in ones.
    pub(crate) fn set_footer_items(&self, items: Option<String>) {
        self.update_footer(|f| f.items = items);
    }

    /// Change the footer and tell every client; nothing is sent when it did not change. Under the
    /// lock `attach` reads, for the reason `announce_config` gives.
    fn update_footer(&self, change: impl FnOnce(&mut AgentFooter)) {
        let mut inner = self.inner.lock().unwrap();
        let mut footer = inner.footer.clone();
        change(&mut footer);
        if footer == inner.footer {
            return;
        }
        inner.footer = footer.clone();
        let _ = self.global.send(ServerMsg::AgentFooter {
            agent: self.name.clone(),
            footer,
        });
    }

    /// Show `text` in the pane's footer or header in place of its built-in content, or put the
    /// built-in back with none.
    pub(crate) fn set_zone(&self, zone: crate::zone::Zone, text: Option<wheel_proto::ZoneText>) {
        self.update_footer(|footer| match zone {
            crate::zone::Zone::Footer => footer.footer_zone = text,
            crate::zone::Zone::Header => footer.header_zone = text,
        });
    }

    /// Record the agent's background tasks, watch the files they write their output to, and tell
    /// every client. True when a task joined or ended.
    fn set_tasks(self: &Arc<Self>, mut tasks: Vec<BackgroundTask>) -> bool {
        one_line_names(&mut tasks);
        let ids = |list: &[BackgroundTask]| list.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        let joined_or_ended = {
            let mut held = self.tasks.lock().unwrap();
            let changed = ids(&held) != ids(&tasks);
            if changed {
                let shells = tasks.iter().filter(|t| t.kind == wheel_proto::TaskKind::Shell).count();
                tracing::info!(agent = %self.name, shells, agents = tasks.len() - shells, ids = ?ids(&tasks), "background tasks");
                // A task leaving the list has ended: it keeps its last lines, read before its
                // output stops being watched.
                let mut gone: Vec<BackgroundTask> = held.iter().filter(|t| !tasks.iter().any(|n| n.id == t.id)).cloned().collect();
                self.outputs.lock().unwrap().fill(&mut gone);
                self.ended.lock().unwrap().finish(gone);
            }
            *held = tasks.clone();
            changed
        };
        let ping = self.output_ping.clone();
        self.outputs.lock().unwrap().sync(&tasks, move || {
            let _ = ping.send(());
        });
        if joined_or_ended {
            let agent = self.clone();
            tokio::task::spawn_blocking(move || agent.publish_tasks());
        } else {
            // Progress alone goes out with the output, at most once a second.
            let _ = self.output_ping.send(());
        }
        joined_or_ended
    }

    /// Record how the task `id` ended; a task still running takes it when it leaves the list.
    fn task_ended(self: &Arc<Self>, id: String, end: wheel_proto::TaskEnd) {
        if self.ended.lock().unwrap().end(id, end) {
            let agent = self.clone();
            tokio::task::spawn_blocking(move || agent.publish_tasks());
        }
    }

    /// Stop the running background task `task`; the answer says whether the agent took the request.
    pub async fn stop_task(&self, task: String) -> Result<(), String> {
        if !self.tasks.lock().unwrap().iter().any(|t| t.id == task) {
            return Err(format!("no running background task {task}"));
        }
        let (reply, answer) = oneshot::channel();
        self.cmds
            .send(Cmd::StopTask { task, reply })
            .map_err(|_| format!("agent {} is not running", self.name))?;
        answer
            .await
            .map_err(|_| format!("agent {} stopped before it answered", self.name))?
    }

    /// Take output the agent streamed for a running task; the footer follows within a second.
    /// Output that arrives after its task ended is dropped.
    fn take_task_output(&self, id: &str, chunk: &str) {
        if !self.tasks.lock().unwrap().iter().any(|t| t.id == id) {
            return;
        }
        self.outputs.lock().unwrap().append(id, chunk);
        let _ = self.output_ping.send(());
    }

    /// Send the footer with each task's output read again. It reads files, so it runs on a
    /// blocking thread. The task list stays locked until the footer is sent, so a publish that
    /// read an older list can never overwrite the footer of a newer one.
    fn publish_tasks(&self) {
        let held = self.tasks.lock().unwrap();
        let mut tasks = held.clone();
        self.outputs.lock().unwrap().fill(&mut tasks);
        let finished: Vec<BackgroundTask> = self.ended.lock().unwrap().finished.iter().cloned().collect();
        self.update_footer(|footer| {
            footer.tasks = tasks;
            footer.finished = finished;
        });
        drop(held);
    }

    /// Send the footer again whenever a task's output changes, at most once a second: a build
    /// writing thousands of lines a second sends one update a second, each with the latest lines.
    fn pump_task_output(self: &Arc<Self>, mut pings: mpsc::UnboundedReceiver<()>) {
        let agent = Arc::downgrade(self);
        tokio::spawn(async move {
            while pings.recv().await.is_some() {
                while pings.try_recv().is_ok() {}
                let Some(live) = agent.upgrade() else { break };
                let _ = tokio::task::spawn_blocking(move || live.publish_tasks()).await;
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }

    /// The recent output of the running task `task`: its last 256 KB, and whether earlier output
    /// was left out.
    pub fn task_output(&self, task: &str) -> Result<(String, bool), String> {
        let found = self.tasks.lock().unwrap().iter().find(|t| t.id == task).cloned();
        let task = found.ok_or_else(|| format!("no running background task {task}"))?;
        let read = self.outputs.lock().unwrap().read(&task);
        match &read {
            Ok((text, truncated)) => tracing::info!(agent = %self.name, task = %task.id, bytes = text.len(), truncated, "task output read"),
            Err(e) => tracing::warn!(agent = %self.name, task = %task.id, error = %e, "task output read failed"),
        }
        read
    }

    /// Read the branch and changes of the directory the agent works in, in a task of its own: the
    /// agent's event loop never waits for git.
    fn refresh_git(self: &Arc<Self>) {
        let agent = self.clone();
        tokio::spawn(async move {
            let (branch, added, removed) = checkout::changes(&agent.cwd).await;
            agent.update_footer(|footer| {
                footer.branch = branch;
                footer.added = added;
                footer.removed = removed;
            });
        });
    }

    pub fn state(&self) -> AgentState {
        self.inner.lock().unwrap().state.clone()
    }

    /// The provider of the model in force, the `anthropic` of `anthropic/claude-sonnet-4-5`; None while no model option says.
    pub fn model_provider(&self) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        let option = inner.config.iter().find(|o| o.category.as_deref() == Some("model"))?;
        let ConfigKind::Select { current, .. } = &option.kind else { return None };
        current.split_once('/').map(|(provider, _)| provider.to_owned()).filter(|p| !p.is_empty())
    }

    pub fn attach(&self) -> AgentAttachment {
        let inner = self.inner.lock().unwrap();
        AgentAttachment {
            state: inner.state.clone(),
            events: inner.events.iter().chain(&inner.queued).cloned().collect(),
            config: inner.config.clone(),
            context: inner.context,
            rx: self.tx.subscribe(),
        }
    }

    /// Change one config option. Refused at once, naming the phase, while the agent has no
    /// agent; otherwise waits for the agent to take it, so a caller learns why it was refused. The new values reach every client as a `agent_config` broadcast.
    pub async fn set_config(&self, config: String, value: String) -> Result<(), String> {
        // Refused while no agent is there: the command would otherwise wait in the channel until
        // one connects, which for a slow agent is tens of seconds, and answer with a stop if it
        // never does.
        if let Some(why) = without_agent(&self.inner.lock().unwrap().state) {
            return Err(format!(
                "agent {} {why}, so it has no config to change",
                self.name
            ));
        }
        let (reply, answer) = oneshot::channel();
        self.cmds
            .send(Cmd::SetConfig {
                config,
                value,
                reply,
            })
            .map_err(|_| format!("agent {} is not running", self.name))?;
        answer
            .await
            .map_err(|_| format!("agent {} stopped before it answered", self.name))?
    }

    /// The config directory the agent runs with; none when it runs with the agent's own default.
    pub fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    /// The effective permission controls, retained for process restarts and conversation switches.
    pub fn permissions(&self) -> AgentPermissions {
        let started = self.permissions.lock().unwrap().clone();
        let inner = self.inner.lock().unwrap();
        let selection = |id: &str| inner.config.iter().find_map(|option| {
            match &option.kind {
                ConfigKind::Select { current, .. } if option.id == id => Some(current.clone()),
                _ => None,
            }
        });
        let mode = inner.config.iter().find_map(|option| {
            match (&option.kind, option.category.as_deref()) {
                (ConfigKind::Select { current, .. }, Some("mode")) => Some(current.clone()),
                _ => None,
            }
        });
        let mode = match mode {
            // Codex can derive `untrusted` from project trust, but rejects it as an explicit
            // configured policy. Let Codex derive it again instead of persisting an override.
            Some(mode) if self.harness == Harness::Codex && !crate::codex::valid_policy(&mode) => None,
            mode => mode.or(started.permission_mode),
        };
        let sandbox = selection("sandbox");
        let profile = selection("permissions");
        let resolved = sandbox.is_some() || profile.is_some() || selection("sandbox_status").is_some();
        let profile = if resolved { profile } else { started.permission_profile };
        let sandbox = if resolved { sandbox } else { started.sandbox };
        AgentPermissions {
            permission_mode: mode,
            sandbox: if profile.is_some() { None } else { sandbox },
            approvals_reviewer: selection("reviewer").or(started.approvals_reviewer),
            permission_profile: profile,
        }
    }

    /// The permission mode the running agent is in: the current value of its `mode` option.
    pub fn permission_mode(&self) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        inner
            .config
            .iter()
            .find_map(|option| match (&option.kind, option.category.as_deref()) {
                (ConfigKind::Select { current, .. }, Some("mode")) => Some(current.clone()),
                _ => None,
            })
    }

    /// Record a mode the agent changed on its own. Only the option the agent put in the `mode`
    /// category moves. The whole read-modify-write runs under one lock, so a set landing at the
    /// same moment cannot be overwritten by a stale copy.
    fn set_current_mode(&self, mode: &str) {
        let mut inner = self.inner.lock().unwrap();
        let Some(option) = inner
            .config
            .iter_mut()
            .find(|option| option.category.as_deref() == Some("mode"))
        else {
            return;
        };
        let ConfigKind::Select { current, .. } = &mut option.kind else {
            return;
        };
        if current != mode {
            *current = mode.to_string();
            self.announce_config(&inner);
        }
    }

    /// The name of option `id` when the agent takes it only at a turn's start; None for any other.
    fn next_turn_option(&self, id: &str) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        inner.config.iter().find(|o| o.id == id && o.next_turn).map(|o| o.name.clone())
    }

    /// Replace the stored options and tell every client. Called with whatever the agent last sent:
    /// its start, a set's reply, or a change it made itself.
    fn set_config_options(&self, options: Vec<ConfigOption>) {
        let mut inner = self.inner.lock().unwrap();
        if inner.config == options {
            return;
        }
        inner.config = options;
        self.keep_models(&inner.config);
        self.announce_config(&inner);
    }

    /// Write the models the program just listed to `models_file`, when they changed.
    fn keep_models(&self, options: &[ConfigOption]) {
        let listed = options.iter().find(|o| o.id == "model").and_then(|o| match &o.kind {
            ConfigKind::Select { choices, .. } => Some(choices),
            _ => None,
        });
        let (Some(path), Some(listed)) = (&self.models_file, listed.filter(|c| !c.is_empty())) else {
            return;
        };
        let Ok(bytes) = serde_json::to_vec(listed) else { return };
        if std::fs::read(path).is_ok_and(|kept| kept == bytes) {
            return;
        }
        if let Err(e) = crate::private_file::write(path, &bytes) {
            tracing::warn!(agent = %self.name, file = %path.display(), error = %e, "cannot keep the model list");
        }
    }

    pub(crate) fn launch_model(&self) -> Option<String> {
        self.launch_model.lock().unwrap().clone()
    }

    /// Store options a running agent process changed (a set's reply, or `/model` in the chat),
    /// keeping a changed model for the next process.
    fn change_config_options(&self, options: Vec<ConfigOption>) {
        let before = model_option(&self.inner.lock().unwrap().config).cloned();
        if let (Some(before), Some(current)) = (before, model_option(&options)) {
            if before != *current {
                // Named even when it is the default: a resumed conversation otherwise keeps the
                // model it last answered with.
                *self.launch_model.lock().unwrap() = Some(current.clone());
            }
        }
        self.set_config_options(options);
    }

    /// The model the agent runs: the `model` control's current choice when the agent offers one,
    /// else the one its next process starts with, else None.
    pub fn model(&self) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        let chosen = model_option(&inner.config).cloned();
        chosen.or_else(|| self.launch_model())
    }

    /// How full the conversation's context window is, as the agent last reported it.
    pub fn context(&self) -> Option<ContextUse> {
        self.inner.lock().unwrap().context
    }

    /// Store the context use the agent reported and tell every client; true when it changed.
    /// Under the lock `attach` reads, for the reason `announce_config` gives.
    fn set_context(&self, context: Option<ContextUse>) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if inner.context == context {
            return false;
        }
        inner.context = context;
        let _ = self.global.send(ServerMsg::AgentContext {
            agent: self.name.clone(),
            context,
        });
        true
    }

    /// The slash commands the agent accepts, once it has listed them.
    pub fn commands(&self) -> Option<Vec<String>> {
        self.inner.lock().unwrap().commands.clone()
    }

    /// Store the agent's command list and tell every client. Under the lock `attach` reads, for the
    /// reason `announce_config` gives.
    fn set_commands(&self, commands: Vec<String>) {
        let mut inner = self.inner.lock().unwrap();
        if inner.commands.as_ref() == Some(&commands) {
            return;
        }
        inner.commands = Some(commands.clone());
        let _ = self.global.send(ServerMsg::AgentCommands {
            agent: self.name.clone(),
            commands,
        });
    }

    /// The notice a client shows over this agent now, if one is up.
    pub fn notice(&self) -> Option<String> {
        self.inner.lock().unwrap().notice.clone()
    }

    /// Put a notice up over the agent, or take it down with `None`, and tell every client. Under
    /// the lock `attach` reads, for the reason `announce_config` gives.
    pub fn set_notice(&self, notice: Option<String>) {
        let mut inner = self.inner.lock().unwrap();
        if inner.notice == notice {
            return;
        }
        inner.notice = notice.clone();
        let _ = self.global.send(ServerMsg::AgentNotice {
            agent: self.name.clone(),
            notice,
        });
    }

    /// Send the stored options to every client, under the lock that holds them, so two updaters
    /// cannot store A then B and broadcast B then A — and so an `attach` cannot hand out a list
    /// older than a broadcast the same client already saw.
    fn announce_config(&self, inner: &Inner) {
        let _ = self.global.send(ServerMsg::AgentConfig {
            agent: self.name.clone(),
            options: inner.config.clone(),
        });
    }

    /// Stamp an event, record it and broadcast it, under the lock attach() reads, so no attach
    /// misses or repeats one. Consecutive text chunks are merged in the stored transcript.
    fn push(&self, event: AgentEvent) {
        self.push_locked(&mut self.inner.lock().unwrap(), event);
    }

    /// Put an event that did not come from the agent program in the transcript, stamped and
    /// broadcast like the agent's own (a card the agent posted through `wheel`).
    pub(crate) fn post(&self, event: AgentEvent) {
        self.push(event);
    }

    /// The steps the agent lists for its work, from its last `plan` event; empty when it lists none.
    pub(crate) fn steps(&self) -> Vec<PlanItem> {
        self.inner.lock().unwrap().footer.steps.clone()
    }

    /// Hold `steps` as the agent's list and tell every client.
    fn set_steps_locked(&self, inner: &mut Inner, steps: Vec<PlanItem>) {
        if inner.footer.steps == steps {
            return;
        }
        inner.footer.steps = steps;
        self.steps_unsaved.store(true, Ordering::SeqCst);
        let _ = self.global.send(ServerMsg::AgentFooter { agent: self.name.clone(), footer: inner.footer.clone() });
    }

    /// Have the pane save the steps when they changed since it last did.
    fn save_steps(&self, config: &AgentConfig) {
        if self.steps_unsaved.swap(false, Ordering::SeqCst) {
            if let Some(saved) = &config.on_saved {
                saved();
            }
        }
    }

    /// Post the list `change` makes of the agent's steps, reading and posting under one lock so
    /// two changes at once both count.
    pub(crate) fn change_steps(&self, change: impl FnOnce(Vec<PlanItem>) -> Result<Vec<PlanItem>, String>) -> Result<Vec<PlanItem>, String> {
        let mut inner = self.inner.lock().unwrap();
        let entries = change(inner.footer.steps.clone())?;
        self.push_locked(&mut inner, AgentEvent::Plan { entries: entries.clone() });
        Ok(entries)
    }

    /// The build or test command `event` reports failing, if it does: a command call that ends
    /// `failed`, its command read from the call already in the transcript.
    fn failed_build(&self, event: &AgentEvent) -> Option<String> {
        let command = |tool_kind: &str, title: &str, detail: &Option<String>| {
            (tool_kind == "execute").then(|| detail.clone().unwrap_or_else(|| title.to_string()))
        };
        let command = match event {
            AgentEvent::ToolCall { status, tool_kind, title, detail, .. } if status == "failed" => {
                command(tool_kind, title, detail)
            }
            AgentEvent::ToolUpdate { id, status: Some(status), .. } if status == "failed" => {
                let inner = self.inner.lock().unwrap();
                inner.events.iter().rev().find_map(|e| match &e.event {
                    AgentEvent::ToolCall { id: call, tool_kind, title, detail, .. } if call == id => {
                        command(tool_kind, title, detail)
                    }
                    _ => None,
                })
            }
            _ => None,
        }?;
        build_command(&command).then_some(command)
    }

    /// The files `event` reports written: the paths of the file edits in a tool call that ends
    /// `completed`, its edits read from the call already in the transcript.
    fn written_files(&self, event: &AgentEvent) -> Vec<String> {
        let paths = |content: &[ToolContent]| -> Vec<String> {
            let mut paths: Vec<String> = Vec::new();
            for c in content {
                if let ToolContent::Diff { path, .. } = c {
                    if !path.is_empty() && !paths.contains(path) {
                        paths.push(path.clone());
                    }
                }
            }
            paths
        };
        match event {
            AgentEvent::ToolCall { status, content, .. } if status == "completed" => paths(content),
            AgentEvent::ToolUpdate { id, status: Some(status), .. } if status == "completed" => {
                let inner = self.inner.lock().unwrap();
                inner.events.iter().rev().find_map(|e| match &e.event {
                    AgentEvent::ToolCall { id: call, content, .. } if call == id => Some(paths(content)),
                    _ => None,
                })
                .unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }

    /// An event of the agent's turn. Dropped while the running turn is being unsent: its message
    /// is gone from the conversation, so nothing it produces belongs to it.
    fn push_agent(&self, event: AgentEvent) {
        let mut inner = self.inner.lock().unwrap();
        if inner.unsent.is_none() {
            self.push_locked(&mut inner, event);
        }
    }

    /// The running turn ended; true when it was an unsent one, which ends without an event.
    fn end_unsent(&self, turn: u64) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if inner.unsent != Some(turn) {
            return false;
        }
        inner.unsent = None;
        inner.running = None;
        true
    }

    fn push_locked(&self, inner: &mut Inner, event: AgentEvent) {
        if inner.running.is_some()
            && !matches!(event, AgentEvent::TurnStart { .. })
        {
            inner.answered = true;
        }
        if let AgentEvent::Plan { entries } = &event {
            self.set_steps_locked(inner, entries.clone());
        }
        let event = StampedEvent::now(event);
        Self::record(inner, event.clone());
        let _ = self.tx.send(event);
        let note = working_note(&inner.events);
        if note != inner.note {
            inner.note = note;
            // A status is recomputed on a footer message, and the footer is unchanged: the note is
            // read when the status is built.
            let _ = self.global.send(ServerMsg::AgentFooter { agent: self.name.clone(), footer: inner.footer.clone() });
        }
    }

    /// Add an event to the stored transcript only. A merged chunk keeps the first chunk's stamp,
    /// so a reply or a thought is dated from when it began.
    fn record(inner: &mut Inner, event: StampedEvent) {
        match fold_event(inner.events.back_mut().map(|e| &mut e.event), &event.event) {
            Fold::Merged(delta) => inner.event_bytes = inner.event_bytes.saturating_add_signed(delta),
            Fold::Dropped => {}
            Fold::Append => {
                inner.event_bytes += event_bytes(&event.event);
                inner.events.push_back(event);
            }
        }
        while inner.events.len() > TRANSCRIPT_CAP
            || (inner.event_bytes > TRANSCRIPT_BYTES && inner.events.len() > 1)
        {
            if let Some(old) = inner.events.pop_front() {
                inner.event_bytes -= event_bytes(&old.event);
            }
        }
        Self::trim_lone_text(inner);
    }

    /// A single reply or thought that grew past the byte budget on its own: drop the start of its
    /// text and put `TEXT_TRUNCATED` there, so a client sees the cut. Trims down to seven eighths
    /// of the budget, so a reply still growing does not copy its text on every chunk.
    fn trim_lone_text(inner: &mut Inner) {
        if inner.event_bytes <= TRANSCRIPT_BYTES {
            return;
        }
        let Some(StampedEvent {
            event: AgentEvent::Text { text } | AgentEvent::Thought { text },
            ..
        }) = inner.events.back_mut()
        else {
            return;
        };
        let kept_marker = if text.starts_with(TEXT_TRUNCATED) {
            TEXT_TRUNCATED.len()
        } else {
            0
        };
        let target = TRANSCRIPT_BYTES - TRANSCRIPT_BYTES / 8;
        let mut cut = kept_marker + (inner.event_bytes - target);
        while !text.is_char_boundary(cut) {
            cut += 1;
        }
        text.replace_range(kept_marker..cut, "");
        if kept_marker == 0 {
            text.insert_str(0, TEXT_TRUNCATED);
        }
        inner.event_bytes = inner.events.iter().map(|e| event_bytes(&e.event)).sum();
    }

    /// Add a resumed conversation's history to the transcript, numbering its turns now. A message
    /// sent while the agent was starting already holds a turn id, so it can carry a lower id than
    /// the history; ids stay unique, and every client matches turns by id. Returns how many events
    /// the transcript holds.
    ///
    /// Recorded without broadcasting: a history is a whole transcript arriving at once, not a
    /// conversation happening. A client that was sent each event live would show the history
    /// appended to whatever it already had. `took_conversation` tells it instead, and it takes the
    /// transcript whole.
    fn commit_history(&self, history: History) -> usize {
        let mut inner = self.inner.lock().unwrap();
        // The history is read with no times the transcript keeps, so its events carry none.
        for event in history_events(history, || self.next_turn.fetch_add(1, Ordering::SeqCst)) {
            Self::record(&mut inner, StampedEvent::unstamped(event));
        }
        if inner.title.is_none() {
            let first = inner.events.iter().find_map(|e| match &e.event {
                AgentEvent::User { text, .. } => title_of(text),
                _ => None,
            });
            self.set_title_locked(&mut inner, first);
        }
        inner.events.len()
    }

    fn set_state(&self, state: AgentState) {
        self.inner.lock().unwrap().state = state.clone();
        let _ = self.global.send(ServerMsg::AgentStateChanged {
            agent: self.name.clone(),
            state,
        });
    }

    /// Start one agent process for this agent in `conversation`.
    fn launch(&self, config: &AgentConfig, conversation: Conversation, permissions: AgentPermissions, model: Option<String>) -> Result<DriverHandle, String> {
        tracing::info!(agent = %self.name, conversation = ?conversation, command = %config.command, "agent launch");
        let launched = driver::launch(Launch {
            agent: config.agent,
            command: config.command.clone(),
            cwd: config.cwd.clone(),
            config_dir: config.home.clone(),
            brief: config.brief.clone(),
            env: config.env.clone(),
            conversation,
            model,
            permissions,
            voice: self.voice.clone(),
            voice_agent: false,
            uploads: config.uploads.clone(),
        });
        if let Ok(agent) = &launched {
            self.agent_pid.store(agent._group.0, Ordering::SeqCst);
            let stops = agent.stops_tasks;
            self.update_footer(|footer| footer.stops_tasks = stops);
        }
        launched
    }

    /// The agent's program, with any arguments of its own.
    pub fn command(&self) -> &str {
        &self.command
    }

    /// The environment the agent's process runs with, beyond the daemon's own.
    pub fn env(&self) -> &[(String, String)] {
        &self.env
    }

    /// Every event of the agent's conversation from now on, as attached clients get them.
    pub fn subscribe(&self) -> broadcast::Receiver<StampedEvent> {
        self.tx.subscribe()
    }

    /// Turn the voice line on or off for this agent's next turns.
    pub fn set_voice(&self, on: bool) {
        self.voice.set(on);
    }

    /// What the person heard of a reply they stopped, told with the next turn.
    pub fn set_voice_heard(&self, heard: String) {
        self.voice.set_heard(heard);
    }

    /// The pid of the agent process this agent runs now, if one has started.
    pub fn agent_pid(&self) -> Option<u32> {
        Some(self.agent_pid.load(Ordering::SeqCst)).filter(|pid| *pid > 0)
    }

    /// The agent's processes, from the first spawn until one stops. A switch to another
    /// conversation starts a new process, which replaces the running one once it is ready.
    async fn run(
        self: Arc<Self>,
        config: &AgentConfig,
        perms: Arc<Perms>,
        cmd_rx: &mut mpsc::UnboundedReceiver<Cmd>,
        queue: &mut Queue,
        steered: &mut Steered,
        merged: &mut Vec<u64>,
    ) -> Result<(), Stop> {
        // A process that stopped took the messages it held with it; they go first in the next.
        for (turn, text) in steered.drain(..).rev() {
            queue.push_front((turn, Waiting::Prompt(text)));
        }
        // An agent started in a missing directory fails in ways that differ per agent; say why.
        if !config.cwd.is_dir() {
            return Err(Stop::Refused(format!("{} is not a directory", config.cwd.display())));
        }
        // Keep the effective permissions before dropping this process's controls, so a crash or
        // conversation switch retains the selected reviewer, policy and sandbox/profile.
        let permissions = self.permissions();
        *self.permissions.lock().unwrap() = permissions;
        // The options belong to the agent process, not the conversation. Drop the last one's
        // before this one starts, so one that never gets that far cannot leave a dead process's
        // controls on screen for a client to set.
        self.set_config_options(Vec::new());
        let home = claude::store(config.home.as_deref());
        // A restored agent pane's first agent process resumes the conversation the layout names;
        // every later one resumes the one the agent is in, if the agent holds it on disk. The
        // flag clears once one is ready, so a start that fails tries the saved conversation again
        // rather than letting a fresh one replace it.
        let first = self.restored.load(Ordering::SeqCst);
        let saved = if first {
            self.conversation_id()
        } else if self.held.load(Ordering::SeqCst) {
            // The agent works in a conversation the saved one did not give way to; resuming the
            // saved one would swap it for a transcript the agent never had.
            None
        } else {
            self.saved_conversation()
        };
        // Claude Code keeps its conversations where wheel reads them; Codex hands a resumed
        // conversation's history over when it opens it.
        let reads_store = config.agent == Harness::Claude;
        // The saved conversation's transcript is not in the store at all, so no later start can
        // reopen it either.
        let mut gone = false;
        let mut history = match (&saved, &home) {
            (Some(id), Some(home)) if reads_store => {
                let (home, cwd, id) = (home.clone(), config.cwd.clone(), id.clone());
                let (found, missing) = tokio::task::spawn_blocking(move || {
                    let found = claude::history(&home, &cwd, &id);
                    let missing = found.is_none() && claude::missing(&home, &cwd, &id);
                    (found, missing)
                })
                .await
                .map_err(|e| e.to_string())?;
                gone = missing;
                if found.is_none() {
                    tracing::warn!(agent = %self.name, conversation = ?saved, gone, "saved conversation is not in the agent's store");
                }
                found
            }
            _ => None,
        };
        let started = tokio::time::Instant::now();
        let fork = self.fork.lock().unwrap().clone();
        let (mut agent, options, conversation, reported) = match (
            &saved,
            history.is_some() || !reads_store,
        ) {
            // The first process of a forked agent copies the conversation; the copy is read back
            // under the id the agent reports for it.
            _ if fork.is_some() => {
                let (from, turns) = fork.clone().unwrap();
                let conversation = Conversation::Fork {
                    from,
                    turns,
                    id: claude::new_conversation_id(),
                };
                let mut agent = self.launch(config, conversation.clone(), self.permissions(), self.launch_model())?;
                let ready = wait_ready(&mut agent).await?;
                // Claude Code copies into the id it was told; Codex names its own.
                let id = match (&ready.conversation, &conversation) {
                    (Some(id), _) => id.clone(),
                    (None, Conversation::Fork { id, .. }) if config.agent == Harness::Claude => id.clone(),
                    _ => return Err(Stop::Crashed("the agent did not name the conversation it forked".into())),
                };
                if reads_store {
                    // Claude Code writes the copy's transcript with its first message, so the
                    // history is the source's, cut to the turns the fork keeps.
                    if let (Some(home), Some((source, kept))) = (home.clone(), fork.clone()) {
                        let cwd = config.cwd.clone();
                        history = tokio::task::spawn_blocking(move || {
                            claude::history(&home, &cwd, &source).map(|mut h| {
                                h.turns.truncate(kept);
                                h
                            })
                        })
                        .await
                        .map_err(|e| e.to_string())?;
                    }
                } else {
                    history = ready.history;
                }
                if history.is_none() {
                    return Err(format!("the conversation the fork copies could not be read for {id}").into());
                }
                (agent, ready.options, conversation.named(id), ready.context)
            }
            (Some(id), true) => {
                let conversation = Conversation::Resume(id.clone());
                // A driver that finds the conversation gone before starting its agent (pi's)
                // refuses the launch; that is the same failure as an agent that will not open it.
                let opened = match self.launch(config, conversation.clone(), self.permissions(), self.launch_model()) {
                    Ok(mut agent) => wait_ready(&mut agent).await.map(|ready| (agent, ready)),
                    Err(e) => Err(Stop::Crashed(e)),
                };
                match opened {
                    Ok((agent, ready)) => {
                        history = ready.history.or(history);
                        (
                            agent,
                            ready.options,
                            conversation.named(ready.conversation.unwrap_or_else(|| id.clone())),
                            ready.context,
                        )
                    }
                    // A refusal a new conversation would repeat ends the start here.
                    Err(Stop::Refused(e)) => return Err(Stop::Refused(e)),
                    // A conversation the agent will not open: one its store still holds may be a
                    // passing failure, so its id stays saved; one the store lacks is gone.
                    Err(Stop::Crashed(e)) => {
                        if !reads_store {
                            let store = config.home.clone().or_else(|| config.agent.daemon_home());
                            // pi files a conversation under its working directory with links resolved.
                            let cwd = std::fs::canonicalize(&config.cwd).unwrap_or_else(|_| config.cwd.clone());
                            let (kind, id) = (config.agent, id.clone());
                            gone = tokio::task::spawn_blocking(move || {
                                store.is_some_and(|home| {
                                    crate::resume::conversation_gone(kind, &home, &cwd.display().to_string(), &id)
                                })
                            })
                            .await
                            .map_err(|e| e.to_string())?;
                        }
                        tracing::warn!(agent = %self.name, conversation = %id, error = %e, gone, "agent resume failed");
                        history = None;
                        let conversation = Conversation::New(claude::new_conversation_id());
                        let mut agent = self.launch(config, conversation.clone(), self.permissions(), self.launch_model())?;
                        let ready = wait_ready(&mut agent).await?;
                        let conversation = ready
                            .conversation
                            .map_or(conversation.clone(), |id| conversation.named(id));
                        (agent, ready.options, conversation, ready.context)
                    }
                }
            }
            _ => {
                let conversation = Conversation::New(claude::new_conversation_id());
                let mut agent = self.launch(config, conversation.clone(), self.permissions(), self.launch_model())?;
                let ready = wait_ready(&mut agent).await?;
                let conversation = ready
                    .conversation
                    .map_or(conversation.clone(), |id| conversation.named(id));
                (agent, ready.options, conversation, ready.context)
            }
        };
        let start_ms = started.elapsed().as_millis() as u64;
        self.restored.store(false, Ordering::SeqCst);
        *self.fork.lock().unwrap() = None;
        self.set_config_options(options);
        // An agent that reports its context before it is ready (pi, on a resume) has the figure
        // shown before the first new turn; `Some(None)` clears a figure saved with the pane.
        if let Some(context) = reported {
            if self.set_context(context) {
                if let Some(saved) = &config.on_saved {
                    saved();
                }
            }
        }
        match history {
            Some(mut history) => {
                let said = std::mem::take(&mut history.said);
                // A relaunch resumes the conversation the transcript already holds, so the history
                // would be a second copy of it.
                let events = if first {
                    self.commit_history(history)
                } else {
                    self.inner.lock().unwrap().events.len()
                };
                tracing::info!(agent = %self.name, conversation = %conversation.id(), events, start_ms, "agent resumed");
                // A client can attach while the agent is still starting, so it is told the
                // transcript the same way a switch tells it. Its owner saved this id already — it
                // is the one that was read back.
                queue.extend(self.take_carried(Some(&said)).into_iter().map(|(turn, text)| (turn, Waiting::Prompt(text))));
                self.took_conversation(conversation.id(), true, None);
            }
            None => {
                queue.extend(self.take_carried(None).into_iter().map(|(turn, text)| (turn, Waiting::Prompt(text))));
                let load_failed = saved.is_some();
                if load_failed {
                    tracing::info!(agent = %self.name, "agent not resumable");
                    self.set_notice(Some(wheel_proto::AGENT_NOT_REOPENED.into()));
                }
                // A saved figure and saved steps belong to the conversation that did not come back.
                self.set_context(None);
                self.set_steps_locked(&mut self.inner.lock().unwrap(), Vec::new());
                *self.conversation_id.lock().unwrap() = Some(conversation.id().to_string());
                // A conversation that would not reopen keeps its saved id: a transcript that is
                // there but would not load may load next time, and overwriting would turn one
                // flaky start into the permanent loss of a conversation the agent still has. The
                // new one runs this agent; the next start tries the saved one again. A transcript
                // that is not in the store can never load, so the new conversation replaces its id.
                let held = load_failed && !gone;
                self.held.store(held, Ordering::SeqCst);
                if !held {
                    *self.saved_id.lock().unwrap() = None;
                    if let Some(saved) = &config.on_saved {
                        saved();
                    }
                }
            }
        }
        tracing::info!(agent = %self.name, conversation = %conversation.id(), start_ms, "agent ready");
        self.ready_this_run.store(true, Ordering::SeqCst);
        // State first: whoever `settle` wakes reads the state.
        self.set_state(idle(queue.len() + steered.len()));
        self.settle(Ok(()));
        self.refresh_git();

        // The turn the agent is working on.
        let mut running: Option<u64> = None;
        // A turn the agent started itself: it holds the agent Busy but belongs to no prompt.
        let mut unprompted = false;
        loop {
            // A message the agent holds starts the next turn on its own, so nothing is sent
            // before it does.
            if running.is_none() && !unprompted && steered.is_empty() {
                if let Some((turn, waiting)) = queue.pop_front() {
                    let text = match waiting {
                        Waiting::Prompt(text) => text,
                        Waiting::Reload => {
                            // The reload's asker ends this agent; the messages behind it go to the
                            // agent it starts, or come back here if it fails.
                            if self.reach_reload(turn) {
                                queue.clear();
                            } else {
                                self.set_state(idle(queue.len() + steered.len()));
                            }
                            continue;
                        }
                    };
                    if !self.start_turn(turn, false) {
                        tracing::info!(agent = %self.name, turn, "prompt taken back before it started");
                        self.set_state(idle(queue.len() + steered.len()));
                        continue;
                    }
                    self.set_state(AgentState::Busy {
                        queued: queue.len() + steered.len(),
                    });
                    self.save_on_first_prompt(config);
                    tracing::info!(agent = %self.name, turn, chars = text.len(), "prompt start");
                    if self.hand_over(turn).is_some_and(|id| agent.input.prompt(id, text).is_err()) {
                        return Err(exit_reason(&mut agent).await.into());
                    }
                    running = Some(turn);
                    continue;
                }
            }
            tokio::select! {
                cmd = cmd_rx.recv() => match cmd {
                    None => return Ok(()),
                    Some(Cmd::Prompt { turn, text }) => {
                        // An agent that takes input mid-turn, and lets a message not yet taken in
                        // be taken back, gets the message at once, as in its terminal; any other
                        // waits for the turn to end.
                        if agent.steers && agent.withdraws && running.is_some() && queue.is_empty() {
                            tracing::info!(agent = %self.name, turn, "prompt steered into the running turn");
                            if self.hand_over(turn).is_some_and(|id| agent.input.steer(turn, id, text.clone()).is_err()) {
                                return Err(exit_reason(&mut agent).await.into());
                            }
                            steered.push((turn, text));
                        } else {
                            queue.push_back((turn, Waiting::Prompt(text)));
                        }
                        if running.is_some() || unprompted {
                            self.set_state(AgentState::Busy { queued: queue.len() + steered.len() });
                        }
                    }
                    Some(Cmd::Reload { turn }) => {
                        queue.push_back((turn, Waiting::Reload));
                        if running.is_some() || unprompted {
                            self.set_state(AgentState::Busy { queued: queue.len() + steered.len() });
                        }
                    }
                    Some(Cmd::SendNow { turn }) => {
                        if let Some(at) = queue.iter().position(|(t, _)| *t == turn) {
                            let held = queue.remove(at).expect("position is in range");
                            // A turn stopped on a permission request reads nothing until it is
                            // answered, so a steered message would wait there: interrupt it.
                            let blocked = perms.has_pending(&self.name);
                            // A reload is never the agent's to take in: the turn ends for it.
                            if let (turn, Waiting::Prompt(text)) = &held {
                                if agent.steers && running.is_some() && !agent.withdraws && !blocked {
                                    // Not interrupted: the agent takes the message into the turn,
                                    // and since it cannot give it back, it was kept here until now.
                                    tracing::info!(agent = %self.name, turn, "queued message steered now");
                                    if self.hand_over(*turn).is_some_and(|id| agent.input.steer(*turn, id, text.clone()).is_err()) {
                                        return Err(exit_reason(&mut agent).await.into());
                                    }
                                    steered.push((*turn, text.clone()));
                                    continue;
                                }
                            }
                            queue.push_front(held);
                            if running.is_some() || unprompted {
                                tracing::info!(agent = %self.name, turn, "queued message sent now: turn interrupted");
                                if agent.input.cancel().is_err() {
                                    return Err(exit_reason(&mut agent).await.into());
                                }
                            }
                        } else if let Some(at) = steered
                            .iter()
                            .position(|(t, _)| *t == turn)
                            .filter(|_| !agent.withdraws && perms.has_pending(&self.name))
                        {
                            // The agent holds it but its turn is stopped on a permission request:
                            // end the turn, and the message goes again as the next one.
                            let (turn, text) = steered.remove(at);
                            tracing::info!(agent = %self.name, turn, "steered message sent now: turn interrupted");
                            queue.push_front((turn, Waiting::Prompt(text)));
                            if agent.input.cancel().is_err() {
                                return Err(exit_reason(&mut agent).await.into());
                            }
                        } else if steered.iter().any(|(t, _)| *t == turn) {
                            tracing::info!(agent = %self.name, turn, "steered message sent now");
                            if self.hand_over(turn).is_some_and(|id| agent.input.send_now(turn, id).is_err()) {
                                return Err(exit_reason(&mut agent).await.into());
                            }
                        }
                    }
                    Some(Cmd::Retract { turns }) => {
                        queue.retain(|(turn, _)| !turns.contains(turn));
                        let held = steered.len();
                        steered.retain(|(turn, _)| !turns.contains(turn));
                        if steered.len() != held && agent.input.withdraw(turns.clone()).is_err() {
                            return Err(exit_reason(&mut agent).await.into());
                        }
                        self.set_state(if running.is_some() || unprompted {
                            AgentState::Busy { queued: queue.len() + steered.len() }
                        } else {
                            idle(queue.len() + steered.len())
                        });
                    }
                    Some(Cmd::Cancel { turn }) if running == Some(turn) => {
                        tracing::info!(agent = %self.name, turn, "prompt cancel");
                        // A cancelled turn's open permission requests are answered as withdrawn.
                        perms.drop_agent(&self.name);
                        if agent.input.cancel().is_err() {
                            return Err(exit_reason(&mut agent).await.into());
                        }
                    }
                    Some(Cmd::CancelSelfStarted) => {
                        if unprompted {
                            tracing::info!(agent = %self.name, "cancel of the turn the agent started");
                            perms.drop_agent(&self.name);
                            if agent.input.cancel().is_err() {
                                return Err(exit_reason(&mut agent).await.into());
                            }
                        }
                    }
                    Some(Cmd::Cancel { turn }) => {
                        tracing::info!(agent = %self.name, turn, "cancel dropped; that turn already ended");
                    }
                    Some(Cmd::StopTask { task, reply }) => {
                        let input = agent.input.clone();
                        tokio::spawn(async move {
                            let _ = reply.send(input.stop_task(task).await);
                        });
                    }
                    Some(Cmd::SetConfig { config: option, value, reply }) => {
                        // An option the agent takes only at a turn's start would not apply to the
                        // running turn while the value shown said it had, so it is refused until
                        // the turn ends. Any other takes effect inside the running turn, which is
                        // exactly when a mode or model change is worth making.
                        match self.next_turn_option(&option).filter(|_| running.is_some() || unprompted || !steered.is_empty()) {
                            Some(name) => {
                                tracing::info!(agent = %self.name, option = %option, turn = ?running, "agent option refused mid-turn");
                                let _ = reply.send(Err(format!(
                                    "agent {} is in a turn, and {name} applies only from the next one; change it when the turn ends",
                                    self.name
                                )));
                            }
                            None => spawn_config_set(agent.input.clone(), self.clone(), option, value, reply),
                        }
                    }
                    Some(Cmd::Switch { reply, .. }) if running.is_some() || unprompted || !queue.is_empty() || !steered.is_empty() => {
                        // Unreachable by any route a client has: `switch_conversation` refuses
                        // while a turn is running. Answered rather than dropped, so a caller could
                        // never hang on it.
                        let _ = reply.send(Err(format!("agent {} is working; cancel its turn first", self.name)));
                    }
                    // Awaited here rather than spawned: a switch replaces the process this loop
                    // prompts, so it must be done before the next message is read, and there is
                    // no turn running to starve.
                    Some(Cmd::Switch { load, reply }) => {
                        match self.switch(config, load).await {
                            Ok((next, id)) => {
                                // The process left behind is killed as it drops, with its
                                // background tasks; the conversation it was in stays in the store.
                                agent = next;
                                self.set_tasks(Vec::new());
                                let _ = reply.send(Ok(id));
                            }
                            Err(e) => {
                                let _ = reply.send(Err(e));
                            }
                        }
                    }
                },
                event = agent.events.recv() => match event {
                    None => return Ok(()),
                    Some(DriverEvent::Exited { error }) => return error.map_or(Ok(()), |e| Err(Stop::Crashed(e))),
                    Some(DriverEvent::Refused(error)) => return Err(Stop::Refused(error)),
                    Some(DriverEvent::Transcript(event)) => {
                        if let (Some(failed), Some(command)) = (&config.on_build_failed, self.failed_build(&event)) {
                            failed(&command);
                        }
                        if let Some(written) = &config.on_file_written {
                            self.written_files(&event).iter().for_each(|path| written(path));
                        }
                        self.push_agent(event);
                        self.save_steps(config);
                    }
                    Some(DriverEvent::Permission { request, title, tool_call, options, why }) => {
                        if self.inner.lock().unwrap().unsent.is_some() {
                            let _ = agent.input.answer(request, None);
                            continue;
                        }
                        self.ask(&perms, agent.input.clone(), request, PermAsk { title, options, tool_call, why });
                    }
                    Some(DriverEvent::McpFacts { tool_call, mcp }) => perms.set_mcp(&self.name, &tool_call, mcp),
                    // How full the window is: not part of the transcript. Its owner saves it with
                    // the pane.
                    Some(DriverEvent::Context(context)) => {
                        tracing::info!(agent = %self.name, used = ?context.map(|c| c.used), size = ?context.map(|c| c.size), "context use reported");
                        if self.set_context(context) {
                            if let Some(saved) = &config.on_saved {
                                saved();
                            }
                        }
                    }
                    // Folded into the `mode` option so a client has one place to read the mode
                    // from.
                    Some(DriverEvent::Mode(mode)) => self.set_current_mode(&mode),
                    // A task joining or ending may have changed files; its progress did not.
                    Some(DriverEvent::Tasks(tasks)) => {
                        if self.set_tasks(tasks) {
                            self.refresh_git();
                        }
                    }
                    Some(DriverEvent::TaskOutput { id, chunk }) => self.take_task_output(&id, &chunk),
                    Some(DriverEvent::TaskEnded { id, end }) => self.task_ended(id, end),
                    Some(DriverEvent::Commands(commands)) => self.set_commands(commands),
                    // The agent wrote nothing for the new conversation yet, so its id is not
                    // saved until a prompt reaches it, and the old transcript goes.
                    Some(DriverEvent::Conversation { id }) => {
                        self.reset();
                        self.took_conversation(&id, false, config.on_saved.as_ref());
                    }
                    Some(DriverEvent::Ready { options, .. } | DriverEvent::Options(options)) => {
                        self.change_config_options(options);
                    }
                    Some(DriverEvent::SteerRefused { turn }) => {
                        // Not taken in: it goes back to the front of the queue, if its sender has
                        // not taken it back meanwhile.
                        if let Some(at) = steered.iter().position(|(t, _)| *t == turn) {
                            let (turn, text) = steered.remove(at);
                            if self.is_queued(turn) {
                                tracing::info!(agent = %self.name, turn, "steered message refused; queued again");
                                queue.push_front((turn, Waiting::Prompt(text)));
                            }
                        }
                        self.set_state(if running.is_some() || unprompted {
                            AgentState::Busy { queued: queue.len() + steered.len() }
                        } else {
                            idle(queue.len() + steered.len())
                        });
                    }
                    Some(DriverEvent::Steered { turn }) => {
                        steered.retain(|(held, _)| *held != turn);
                        let queued = self.is_queued(turn);
                        if queued && running.is_some() {
                            tracing::info!(agent = %self.name, turn, "steered message taken into the running turn");
                            self.start_turn(turn, true);
                            self.save_steps(config);
                            merged.push(turn);
                        } else if queued && self.start_turn(turn, false) {
                            // The turn it was steered into ended first; the message started its own.
                            tracing::info!(agent = %self.name, turn, "steered message started its own turn");
                            self.save_on_first_prompt(config);
                            running = Some(turn);
                        } else if running.is_none() && !unprompted {
                            // Taken back too late: the agent runs it, so the turn is its own.
                            tracing::info!(agent = %self.name, turn, "withdrawn message ran anyway");
                            unprompted = true;
                            self.inner.lock().unwrap().self_started = true;
                        }
                        self.set_state(AgentState::Busy { queued: queue.len() + steered.len() });
                    }
                    Some(DriverEvent::TurnStart) => {
                        if running.is_none() {
                            tracing::info!(agent = %self.name, "turn started by the agent");
                            unprompted = true;
                            self.inner.lock().unwrap().self_started = true;
                            self.set_state(AgentState::Busy { queued: queue.len() + steered.len() });
                        }
                    }
                    Some(DriverEvent::TurnEnd { .. } | DriverEvent::TurnFailed { .. } | DriverEvent::TurnDropped)
                        if running.is_none() && unprompted =>
                    {
                        tracing::info!(agent = %self.name, "turn started by the agent ended");
                        unprompted = false;
                        self.inner.lock().unwrap().self_started = false;
                        perms.drop_agent(&self.name);
                        self.set_state(idle(queue.len() + steered.len()));
                        self.refresh_git();
                    }
                    Some(DriverEvent::TurnEnd { stop_reason }) => {
                        if let Some(turn) = running.take() {
                            // Nothing this turn asked for can still be answered once it is over.
                            perms.drop_agent(&self.name);
                            tracing::info!(agent = %self.name, turn, %stop_reason, "prompt end");
                            self.end_merged(merged, &stop_reason);
                            if self.end_unsent(turn) {
                                self.set_state(idle(queue.len() + steered.len()));
                                continue;
                            }
                            self.end_turn(AgentEvent::TurnEnd { turn, stop_reason });
                            self.set_state(idle(queue.len() + steered.len()));
                            self.refresh_git();
                        }
                    }
                    Some(DriverEvent::TurnDropped) => {
                        if let Some(turn) = running.take() {
                            perms.drop_agent(&self.name);
                            tracing::info!(agent = %self.name, turn, "prompt end: cancelled before the agent took it in; message dropped");
                            self.end_merged(merged, "cancelled");
                            if !self.end_unsent(turn) {
                                self.end_dropped(turn);
                            }
                            self.set_state(idle(queue.len() + steered.len()));
                        }
                    }
                    Some(DriverEvent::TurnFailed { message }) => {
                        if let Some(turn) = running.take() {
                            perms.drop_agent(&self.name);
                            tracing::warn!(agent = %self.name, turn, error = %message, "prompt failed");
                            self.end_merged(merged, "end_turn");
                            if self.end_unsent(turn) {
                                self.set_state(idle(queue.len() + steered.len()));
                                continue;
                            }
                            self.end_turn(AgentEvent::Error { turn: Some(turn), message });
                            self.set_state(idle(queue.len() + steered.len()));
                            self.refresh_git();
                        }
                    }
                },
            }
        }
    }

    /// The agent writes the conversation out when a prompt reaches it, so from the first one its
    /// id is worth saving — unless a saved conversation that would not reopen is being held.
    fn save_on_first_prompt(&self, config: &AgentConfig) {
        self.save_steps(config);
        if self.held.load(Ordering::SeqCst) {
            return;
        }
        let current = self.conversation_id();
        let changed = {
            let mut saved_id = self.saved_id.lock().unwrap();
            let changed = *saved_id != current;
            *saved_id = current;
            changed
        };
        if let (true, Some(saved)) = (changed, &config.on_saved) {
            saved();
        }
    }

    /// Open a permission request for every client; the first answer goes back to the agent.
    fn ask(&self, perms: &Arc<Perms>, input: DriverInput, request: String, ask: PermAsk) {
        let (_, answer) = perms.open(&self.name, ask.title, ask.options, ask.tool_call, ask.why);
        // A runner still finishing after `stop` must not leave a request nobody can answer:
        // `stop` sets the flag before it withdraws, so one of the two withdraws it.
        if self.stopped.load(Ordering::SeqCst) {
            perms.drop_agent(&self.name);
        }
        // Answering waits on a person; never block the loop for it. A request withdrawn at the
        // end of its turn resolves as withdrawn.
        tokio::spawn(async move {
            let choice = answer.await.ok();
            let _ = input.answer(request, choice);
        });
    }

    /// Move the agent into a fresh conversation, or the past one `load` names, in a new agent
    /// process. Returns that process and the conversation's id once it is ready; a conversation the
    /// store does not hold, or a process that stops before it is ready, leaves the agent where it
    /// was.
    async fn switch(
        &self,
        config: &AgentConfig,
        load: SwitchTo,
    ) -> Result<(DriverHandle, String), String> {
        let (conversation, history) = match load {
            SwitchTo::New => (Conversation::New(claude::new_conversation_id()), None),
            SwitchTo::Rewind(turns) => {
                if turns == 0 {
                    return Err("a rewind keeps at least one turn".into());
                }
                let from = self
                    .conversation_id()
                    .ok_or_else(|| format!("agent {} has no conversation to rewind yet", self.name))?;
                // Claude Code writes the copy's transcript with its first message, so its history
                // is the source's cut to the turns kept; the others hand theirs over when ready.
                let history = if config.agent == Harness::Claude {
                    let home = claude::store(config.home.as_deref());
                    let (cwd, source) = (config.cwd.clone(), from.clone());
                    let history = tokio::task::spawn_blocking(move || {
                        home.and_then(|home| claude::history(&home, &cwd, &source))
                    })
                    .await
                    .map_err(|e| e.to_string())?
                    .map(|mut h| {
                        h.turns.truncate(turns);
                        h
                    })
                    .ok_or_else(|| format!("the agent keeps no conversation {from} to rewind"))?;
                    Some(history)
                } else {
                    None
                };
                (Conversation::Fork { from, turns, id: claude::new_conversation_id() }, history)
            }
            SwitchTo::Resume(id) if config.agent == Harness::Claude => {
                let home = claude::store(config.home.as_deref());
                let (cwd, wanted) = (config.cwd.clone(), id.clone());
                let history = tokio::task::spawn_blocking(move || {
                    home.and_then(|home| claude::history(&home, &cwd, &wanted))
                })
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| {
                    format!(
                        "the agent keeps no conversation {id} for {}",
                        config.cwd.display()
                    )
                })?;
                (Conversation::Resume(id), Some(history))
            }
            // The agent hands over the history when it opens the conversation, or refuses.
            SwitchTo::Resume(id) => (Conversation::Resume(id), None),
        };
        let started = tokio::time::Instant::now();
        // Codex permissions belong to chats: new chats inherit configuration and resumed chats
        // retain their saved policy, reviewer and sandbox/profile. Do not override the destination
        // with the previous chat's permissions.
        let permissions = if config.agent == Harness::Codex {
            AgentPermissions::default()
        } else {
            self.permissions()
        };
        // A Codex chat keeps its own model too, so only what the pane started with is passed.
        let model = if config.agent == Harness::Codex {
            config.model.clone()
        } else {
            self.launch_model()
        };
        let mut agent = self.launch(config, conversation.clone(), permissions.clone(), model.clone())?;
        let ready = wait_ready(&mut agent).await.map_err(|e| {
            tracing::warn!(agent = %self.name, conversation = ?conversation, error = %e, "conversation change failed");
            e.to_string()
        })?;
        let load_ms = started.elapsed().as_millis() as u64;
        // A Claude Code fork is written under the id it was told; the others report their own.
        let id = match (&ready.conversation, &conversation) {
            (Some(id), _) => id.clone(),
            (None, Conversation::Fork { id, .. }) if config.agent == Harness::Claude => id.clone(),
            (None, Conversation::Fork { .. }) => return Err("the agent did not name the conversation it forked".into()),
            (None, other) => other.id().to_string(),
        };
        let options = ready.options;
        let reported = ready.context;
        let history = history.or(ready.history);
        // Once the switch succeeds, fallbacks also belong to the destination. In particular a
        // previous named profile must not reappear when this chat uses a legacy sandbox.
        *self.permissions.lock().unwrap() = permissions;
        self.reset();
        let resumed = history.is_some();
        if let Some(history) = history {
            let events = self.commit_history(history);
            tracing::info!(agent = %self.name, conversation = %id, events, load_ms, "conversation resumed");
        } else {
            tracing::info!(agent = %self.name, conversation = %id, load_ms, "conversation opened");
        }
        *self.launch_model.lock().unwrap() = model;
        self.set_config_options(options);
        if let Some(context) = reported {
            self.set_context(context);
        }
        self.set_notice(None);
        self.took_conversation(&id, resumed, config.on_saved.as_ref());
        Ok((agent, id))
    }
}

/// How long a conversation's title may be.
const TITLE_CHARS: usize = 120;

/// A conversation's history as transcript events: what came before its first prompt, then each
/// turn as the prompt, its start, what the agent did and its end, numbered by `next_turn`.
fn history_events(history: History, mut next_turn: impl FnMut() -> u64) -> Vec<AgentEvent> {
    let mut events = history.before;
    for (text, output) in history.turns {
        let turn = next_turn();
        events.push(AgentEvent::User { turn, text });
        events.push(AgentEvent::TurnStart { turn });
        events.extend(output);
        let stop_reason = "end_turn".into();
        events.push(AgentEvent::TurnEnd { turn, stop_reason });
    }
    events
}

/// A message as a title: its first non-empty line with runs of whitespace made single spaces, cut
/// to `TITLE_CHARS` with an ellipsis. None for a message with no text.
fn title_of(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= TITLE_CHARS {
        return Some(line);
    }
    let cut: String = line.chars().take(TITLE_CHARS).collect();
    Some(format!("{}…", cut.trim_end()))
}

/// The state an agent between turns is in: ready, or busy with what is queued.
fn idle(waiting: usize) -> AgentState {
    if waiting == 0 {
        AgentState::Ready
    } else {
        AgentState::Busy { queued: waiting }
    }
}

/// Why an agent process whose input is closed stopped: its exit, read from the events it left.
async fn exit_reason(agent: &mut DriverHandle) -> String {
    while let Some(event) = agent.events.recv().await {
        if let DriverEvent::Exited { error } = event {
            return error.unwrap_or_else(|| "the agent exited".into());
        }
    }
    "the agent exited".into()
}

/// What a new agent process reports when it is ready.
struct Ready {
    options: Vec<ConfigOption>,
    conversation: Option<String>,
    history: Option<History>,
    /// The context figure the agent reported before it was ready (`Some(None)` is "no figure").
    context: Option<Option<ContextUse>>,
}

/// Why an agent process stopped before or while it ran.
#[derive(Debug)]
enum Stop {
    /// It crashed or exited; a restart may get past it.
    Crashed(String),
    /// It refused the start in a way every restart repeats: a model it does not offer, a
    /// working directory that does not exist.
    Refused(String),
}

impl From<String> for Stop {
    fn from(message: String) -> Self {
        Stop::Crashed(message)
    }
}

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Stop::Crashed(message) | Stop::Refused(message)) = self;
        f.write_str(message)
    }
}

/// Wait for a new agent process to be ready, returning what it reports, or why it stopped first.
async fn wait_ready(agent: &mut DriverHandle) -> Result<Ready, Stop> {
    let mut context = None;
    loop {
        match agent.events.recv().await {
            Some(DriverEvent::Ready {
                options,
                conversation,
                history,
            }) => {
                return Ok(Ready {
                    options,
                    conversation,
                    history,
                    context,
                })
            }
            Some(DriverEvent::Context(reported)) => context = Some(reported),
            Some(DriverEvent::Exited { error }) => {
                return Err(Stop::Crashed(error.unwrap_or_else(|| "the agent exited before it was ready".into())))
            }
            Some(DriverEvent::Refused(error)) => return Err(Stop::Refused(error)),
            None => return Err(Stop::Crashed("the agent exited before it was ready".into())),
            Some(other) => tracing::info!(event = ?other, "agent event before ready dropped"),
        }
    }
}

/// The background tasks an agent has finished, newest first, and the ends the agent reported for
/// tasks still in its list.
#[derive(Default)]
struct EndedTasks {
    finished: VecDeque<BackgroundTask>,
    early: HashMap<String, wheel_proto::TaskEnd>,
}

impl EndedTasks {
    /// Move tasks that left the running list here, each with the end heard for it, or `Ended`.
    fn finish(&mut self, gone: Vec<BackgroundTask>) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        for mut task in gone {
            let end = self.early.remove(&task.id).unwrap_or(wheel_proto::TaskEnd { ended_ms: now, ..Default::default() });
            task.end = Some(end);
            self.finished.retain(|t| t.id != task.id);
            self.finished.push_front(task);
        }
        // Each kind has its own room, so a run of commands never pushes out the subagents a client lists.
        let (mut shells, mut agents) = (0, 0);
        self.finished.retain(|t| {
            let kept = if t.kind == wheel_proto::TaskKind::Agent { &mut agents } else { &mut shells };
            *kept += 1;
            *kept <= wheel_proto::FINISHED_TASKS
        });
    }

    /// Take the end the agent reported for `id`. True when a finished task changed; a task still
    /// running keeps it until it leaves the list.
    fn end(&mut self, id: String, end: wheel_proto::TaskEnd) -> bool {
        if let Some(task) = self.finished.iter_mut().find(|t| t.id == id) {
            let ended_ms = task.end.as_ref().map_or(end.ended_ms, |e| e.ended_ms);
            task.end = Some(wheel_proto::TaskEnd { ended_ms, ..end });
            return true;
        }
        // Ends for tasks never listed are not kept forever.
        if self.early.len() > 64 {
            self.early.clear();
        }
        self.early.insert(id, end);
        false
    }
}

/// The `model` control's current value, when the agent offers one.
fn model_option(options: &[ConfigOption]) -> Option<&String> {
    options.iter().find_map(|o| match (&o.category, &o.kind) {
        (Some(c), ConfigKind::Select { current, .. }) if c == "model" => Some(current),
        _ => None,
    })
}

/// Run a config set beside the loop that reads commands rather than inside it. The set waits on
/// the agent, and a slow agent must not stop a cancel from being heard.
fn spawn_config_set(
    input: DriverInput,
    agent: Arc<Agent>,
    config: String,
    value: String,
    reply: oneshot::Sender<Result<(), String>>,
) {
    let known = agent
        .inner
        .lock()
        .unwrap()
        .config
        .iter()
        .any(|option| option.id == config);
    if !known {
        let _ = reply.send(Err(format!(
            "agent {} has no config option {config}",
            agent.name
        )));
        return;
    }
    let conversation = agent.conversation_id();
    tokio::spawn(async move {
        let answer = match input.set_option(config, value).await {
            // This task outlives the agent process it is talking to. If the agent has moved to
            // another conversation while the reply was in flight, the list belongs to a process
            // nobody is talking to any more.
            Ok(_) if agent.conversation_id() != conversation => Err(format!(
                "agent {} restarted before the agent answered",
                agent.name
            )),
            Ok(options) => {
                agent.change_config_options(options);
                Ok(())
            }
            Err(e) => Err(e),
        };
        let _ = reply.send(answer);
    });
}

/// What an event adds to the transcript budget: its text, including diff text, plus a flat 64 for
/// the rest.
fn event_bytes(event: &AgentEvent) -> usize {
    64 + match event {
        AgentEvent::User { text, .. }
        | AgentEvent::Reload { text, .. }
        | AgentEvent::Text { text }
        | AgentEvent::Thought { text } => text.len(),
        AgentEvent::ToolCall {
            title,
            content,
            detail,
            ..
        } => title.len() + detail.as_ref().map_or(0, String::len) + content_bytes(content),
        AgentEvent::ToolUpdate { title, content, .. } => {
            title.as_ref().map_or(0, String::len) + content.as_deref().map_or(0, content_bytes)
        }
        AgentEvent::Error { message, .. } => message.len(),
        AgentEvent::Plan { entries } => entries.iter().map(|e| e.content.len()).sum(),
        AgentEvent::TurnStart { .. }
        | AgentEvent::TurnEnd { .. }
        | AgentEvent::Retract { .. }
        | AgentEvent::TextRevised { .. }
        | AgentEvent::ThoughtRevised { .. }
        | AgentEvent::Mode { .. }
        | AgentEvent::Card { .. }
        | AgentEvent::Unknown(_) => 0,
    }
}

/// Bytes of text and diff text.
fn content_bytes(content: &[ToolContent]) -> usize {
    content
        .iter()
        .map(|c| match c {
            ToolContent::Text { text } => text.len(),
            ToolContent::Diff {
                old_text, new_text, ..
            } => old_text.as_ref().map_or(0, String::len) + new_text.len(),
            ToolContent::Unknown => 0,
        })
        .sum()
}

/// Whether `command` builds or tests code: a shell command any of whose steps starts with a
/// build or test tool (`cargo test`, `xcodebuild`, `make`, `npm test`, …), after any `cd` or
/// environment assignment.
pub(crate) fn build_command(command: &str) -> bool {
    const TOOLS: &[&[&str]] = &[
        &["cargo", "build"], &["cargo", "test"], &["cargo", "check"], &["cargo", "clippy"], &["cargo", "nextest"],
        &["xcodebuild"], &["swift", "build"], &["swift", "test"], &["make"], &["just"], &["zig", "build"],
        &["go", "build"], &["go", "test"], &["npm", "test"], &["npm", "run", "build"], &["npm", "run", "test"],
        &["pnpm", "test"], &["pnpm", "build"], &["yarn", "test"], &["yarn", "build"], &["bun", "test"],
        &["pytest"], &["tsc"], &["jest"], &["vitest"], &["gradle"], &["./gradlew"], &["mvn"],
    ];
    command.split(['&', '|', ';', '\n']).any(|step| {
        let words: Vec<&str> = step
            .split_whitespace()
            .skip_while(|w| w.contains('=') && !w.starts_with('-'))
            .collect();
        TOOLS.iter().any(|tool| words.len() >= tool.len() && words[..tool.len()] == **tool)
    })
}

/// A task's name labels one row, and Codex's is the command as written, newlines and all.
fn one_line_names(tasks: &mut [BackgroundTask]) {
    for task in tasks {
        task.name = crate::submit::one_line(&task.name, usize::MAX);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn build_and_test_commands_are_known_after_cd_and_env() {
        assert!(super::build_command("cargo test -p parser"));
        assert!(super::build_command("cd daemon && RUST_LOG=debug cargo build 2>&1 | tail -40"));
        assert!(super::build_command("make build"));
        assert!(super::build_command("xcodebuild -scheme Wheel"));
        assert!(!super::build_command("ls -la"));
        assert!(!super::build_command("cargo fmt"));
        assert!(!super::build_command("echo make"));
    }

    #[test]
    fn finished_commands_leave_the_finished_subagents_listed() {
        use wheel_proto::{TaskKind, FINISHED_TASKS};
        let task = |id: String, kind| BackgroundTask { id, kind, ..Default::default() };
        let mut ended = EndedTasks::default();
        ended.finish(vec![task("agent".into(), TaskKind::Agent)]);
        ended.finish((0..FINISHED_TASKS + 5).map(|i| task(format!("shell {i}"), TaskKind::Shell)).collect());
        assert_eq!(ended.finished.len(), FINISHED_TASKS + 1);
        assert!(ended.finished.iter().any(|t| t.id == "agent"));
        assert!(!ended.finished.iter().any(|t| t.id == "shell 0"));
    }

    #[test]
    fn a_tasks_name_is_one_line_and_its_command_is_as_written() {
        let command = "/bin/bash -lc \"git status --short\nGOFLAGS=-buildvcs=false go test ./...\"";
        let mut tasks = vec![BackgroundTask { name: command.into(), command: Some(command.into()), ..Default::default() }];
        one_line_names(&mut tasks);
        assert_eq!(tasks[0].name, "/bin/bash -lc \"git status --short GOFLAGS=-buildvcs=false go test ./...\"");
        assert_eq!(tasks[0].command.as_deref(), Some(command));
    }

    /// A conversation is titled by its first message cut to one line.
    #[test]
    fn a_title_is_the_first_line_of_the_first_message_cut_to_length() {
        assert_eq!(
            title_of("  Run an improve   critique of\nthe chat view"),
            Some("Run an improve critique of".into())
        );
        assert_eq!(title_of("\n\n  hi \n"), Some("hi".into()));
        assert_eq!(title_of("   \n"), None);
        let long = "a".repeat(300);
        let cut = title_of(&long).unwrap();
        assert_eq!(cut.chars().count(), TITLE_CHARS + 1);
        assert!(cut.ends_with('…'));
    }

    use super::*;

    /// An agent with no runner: `send` queues into a channel nobody reads.
    fn idle_agent() -> (Agent, mpsc::UnboundedReceiver<Cmd>) {
        let (cmds, cmd_rx) = mpsc::unbounded_channel();
        let (output_ping, _) = mpsc::unbounded_channel();
        let agent = Agent {
            name: "w1".into(),
            models_file: None,
            inner: Mutex::new(Inner {
                events: VecDeque::new(),
                event_bytes: 0,
                queued: VecDeque::new(),
                prompts: Vec::new(),
                handed: HashMap::new(),
                carried: None,
                stopping: false,
                running: None,
                answered: false,
                self_started: false,
                footer: AgentFooter::default(),
                unsent: None,
                state: AgentState::Ready,
                note: None,
                config: Vec::new(),
                switching: false,
                notice: None,
                title: None,
                commands: None,
                reload: None,
                context: None,
            }),
            tx: broadcast::channel(16).0,
            cmds,
            next_turn: AtomicU64::new(1),
            global: broadcast::channel(16).0,
            runner: Mutex::new(None),
            stopped: AtomicBool::new(false),
            agent_pid: AtomicU32::new(0),
            tasks: Mutex::new(Vec::new()),
            outputs: Mutex::new(TaskOutputs::default()),
            ended: Mutex::new(EndedTasks::default()),
            output_ping: output_ping.clone(),
            conversation_id: Mutex::new(None),
            restored: AtomicBool::new(false),
            fork: Mutex::new(None),
            saved_id: Mutex::new(None),
            steps_unsaved: AtomicBool::new(false),
            on_message: None,
            held: AtomicBool::new(false),
            ready_this_run: AtomicBool::new(false),
            started: watch::Sender::new(None),
            conversation: watch::Sender::new(0),
            cwd: PathBuf::from("/"),
            home: None,
            harness: Harness::Claude,
            command: "claude".into(),
            env: Vec::new(),
            launch_model: Mutex::new(None),
            permissions: Mutex::new(AgentPermissions::default()),
            voice: Arc::default(),
        };
        (agent, cmd_rx)
    }

    fn tool(n: usize) -> AgentEvent {
        AgentEvent::ToolCall {
            id: n.to_string(),
            title: "ls".into(),
            tool_kind: "execute".into(),
            status: "pending".into(),
            content: vec![],
            detail: None,
        }
    }

    /// What a new wheeld sends of `left`, given a history that holds `said`.
    fn resent(left: Vec<Unfinished>, said: &[Said]) -> Vec<String> {
        let (agent, _rx) = idle_agent();
        agent.queue_carried(Carried::new(left, Some("ended".into())));
        agent.take_carried(Some(said)).into_iter().map(|(_, text)| text).collect()
    }

    #[test]
    fn a_message_steered_into_a_saved_turn_is_sent_again_unless_it_was_saved_too() {
        let (agent, _rx) = idle_agent();
        agent.send("A".into()).unwrap();
        agent.start_turn(1, false);
        let a = agent.hand_over(1).unwrap();
        agent.send("also B".into()).unwrap();
        let b = agent.hand_over(2).unwrap();
        agent.start_turn(2, true);
        let left = agent.unfinished();
        assert_eq!(resent(left.clone(), &[Said::Id(a.clone())]), ["ended", "also B"]);
        assert_eq!(resent(left, &[Said::Id(a), Said::Id(b)]), ["ended"]);
    }

    #[test]
    fn a_queued_message_with_the_text_of_an_earlier_one_is_sent_again_past_the_cap() {
        let (agent, _rx) = idle_agent();
        agent.send("go".into()).unwrap();
        agent.start_turn(1, false);
        let earlier = agent.hand_over(1).unwrap();
        for n in 0..TRANSCRIPT_CAP + 100 {
            agent.push(tool(n));
        }
        agent.send("next".into()).unwrap();
        agent.start_turn(2, false);
        let next = agent.hand_over(2).unwrap();
        agent.send("go".into()).unwrap();
        let said = [Said::Id(earlier), Said::Id(next)];
        assert_eq!(resent(agent.unfinished(), &said), ["ended", "go"]);
    }

    #[test]
    fn without_ids_each_message_stored_since_a_handoff_accounts_for_one() {
        let (agent, _rx) = idle_agent();
        agent.send("go".into()).unwrap();
        agent.start_turn(1, false);
        agent.hand_over(1).unwrap();
        agent.send("go".into()).unwrap();
        agent.hand_over(2).unwrap();
        let left = agent.unfinished();
        let after = left[0].handed.as_ref().unwrap().at_ms + 1000;
        assert_eq!(resent(left.clone(), &[Said::At(1), Said::At(after)]), ["ended", "go"]);
        assert_eq!(resent(left, &[Said::At(1)]), ["go", "go"]);
    }

    #[test]
    fn nothing_is_handed_over_once_wheeld_has_saved_the_messages() {
        let (agent, _rx) = idle_agent();
        agent.send("go".into()).unwrap();
        agent.refuse_messages();
        assert!(agent.hand_over(1).is_none());
    }

    #[test]
    fn a_long_turn_never_drops_a_queued_message() {
        let (agent, _rx) = idle_agent();
        agent.send("first".into()).unwrap();
        agent.start_turn(1, false);
        agent.send("second".into()).unwrap();
        for n in 0..TRANSCRIPT_CAP + 10 {
            agent.push(tool(n));
        }
        let events: Vec<AgentEvent> = agent
            .attach()
            .events
            .into_iter()
            .map(|e| e.event)
            .collect();
        assert_eq!(events.len(), TRANSCRIPT_CAP + 1);
        assert_eq!(
            events.last(),
            Some(&AgentEvent::User {
                turn: 2,
                text: "second".into()
            })
        );
        agent.start_turn(2, false);
        let events: Vec<AgentEvent> = agent
            .attach()
            .events
            .into_iter()
            .map(|e| e.event)
            .collect();
        assert_eq!(
            events[events.len() - 2..],
            [
                AgentEvent::User {
                    turn: 2,
                    text: "second".into()
                },
                AgentEvent::TurnStart { turn: 2 }
            ]
        );
    }

    #[test]
    fn one_reply_over_the_byte_budget_loses_its_start() {
        let (agent, _rx) = idle_agent();
        for _ in 0..6 {
            agent.push(AgentEvent::Text {
                text: format!("{}é", "x".repeat(1024 * 1024 - 2)),
            });
        }
        agent.push(AgentEvent::Text { text: "END".into() });
        let events: Vec<AgentEvent> = agent
            .attach()
            .events
            .into_iter()
            .map(|e| e.event)
            .collect();
        let held: usize = events.iter().map(event_bytes).sum();
        assert!(held <= TRANSCRIPT_BYTES, "{held} bytes held");
        assert_eq!(events.len(), 1);
        let AgentEvent::Text { text } = &events[0] else {
            panic!("not text: {events:?}");
        };
        assert!(text.starts_with(TEXT_TRUNCATED));
        assert_eq!(text.matches(TEXT_TRUNCATED).count(), 1);
        assert!(text.ends_with("END"));
    }

    #[test]
    fn large_diffs_keep_the_transcript_under_its_byte_budget() {
        let (agent, _rx) = idle_agent();
        agent.send("first".into()).unwrap();
        agent.start_turn(1, false);
        agent.send("second".into()).unwrap();
        for n in 0..20 {
            agent.push(AgentEvent::ToolCall {
                id: n.to_string(),
                title: "Edit".into(),
                tool_kind: "edit".into(),
                status: "completed".into(),
                content: vec![ToolContent::Diff {
                    path: "a.rs".into(),
                    old_text: Some("a".repeat(256 * 1024)),
                    new_text: "b".repeat(256 * 1024),
                }],
                detail: None,
            });
        }
        let events: Vec<AgentEvent> = agent
            .attach()
            .events
            .into_iter()
            .map(|e| e.event)
            .collect();
        let held: usize = events.iter().map(event_bytes).sum();
        assert!(held <= TRANSCRIPT_BYTES + 64, "{held} bytes held");
        let calls = events
            .iter()
            .filter(|e| matches!(e, AgentEvent::ToolCall { .. }))
            .count();
        assert!((6..=8).contains(&calls), "{calls} tool calls held");
        assert!(events
            .iter()
            .any(|e| matches!(e, AgentEvent::ToolCall { id, .. } if id == "19")));
        assert_eq!(
            events.last(),
            Some(&AgentEvent::User {
                turn: 2,
                text: "second".into()
            })
        );
    }

    #[test]
    fn a_cancel_stops_only_the_running_turn() {
        let (agent, mut rx) = idle_agent();
        assert_eq!(
            agent.cancel(),
            Err("agent w1 has no running turn to cancel".into())
        );
        agent.send("first".into()).unwrap();
        agent.send("second".into()).unwrap();
        // Queued messages are not the cancel's to take.
        assert_eq!(
            agent.cancel(),
            Err("agent w1 has no running turn to cancel".into())
        );
        assert!(agent.start_turn(1, false));
        assert_eq!(agent.cancel(), Ok(1));
        let sent: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|cmd| match cmd {
                Cmd::Cancel { turn } => Some(turn),
                _ => None,
            })
            .collect();
        assert_eq!(sent, [1]);
    }

    /// A queued message is taken back whole; the running one only until the agent produces an
    /// event, and then it is answered.
    #[test]
    fn a_message_is_taken_back_until_the_agent_answers_it() {
        let (agent, _rx) = idle_agent();
        agent.send("first".into()).unwrap();
        agent.send("second".into()).unwrap();
        agent.send("third".into()).unwrap();
        assert_eq!(agent.unsend(2), Ok("second".into()));
        assert!(!agent.start_turn(2, false));
        assert!(agent.start_turn(1, false));
        // Started, no event yet: unsent, text returned, the transcript forgets it.
        assert_eq!(agent.unsend(1), Ok("first".into()));
        assert!(agent
            .attach()
            .events
            .iter()
            .all(|e| !matches!(e.event, AgentEvent::TurnStart { turn: 1 })
                && !matches!(&e.event, AgentEvent::User { turn: 1, .. })));
        // The agent's late events for it are dropped, and its end makes no `turn_end`.
        agent.push_agent(AgentEvent::Text { text: "late".into() });
        assert!(agent.end_unsent(1));
        assert!(agent.start_turn(3, false));
        agent.push_agent(AgentEvent::Text { text: "hi".into() });
        assert_eq!(
            agent.unsend(3),
            Err("agent w1 has no unanswered message for turn 3".into())
        );
        let events: Vec<_> = agent.attach().events.into_iter().map(|e| e.event).collect();
        assert_eq!(
            events,
            [
                AgentEvent::User { turn: 3, text: "third".into() },
                AgentEvent::TurnStart { turn: 3 },
                AgentEvent::Text { text: "hi".into() },
            ]
        );
    }

    #[test]
    fn clearing_the_queue_leaves_the_running_turn() {
        let (agent, _rx) = idle_agent();
        assert!(agent.clear_queue().is_err());
        for text in ["a", "b", "c"] {
            agent.send(text.into()).unwrap();
        }
        assert!(agent.start_turn(1, false));
        assert_eq!(agent.clear_queue(), Ok(2));
        let users = agent
            .attach()
            .events
            .into_iter()
            .filter(|e| matches!(e.event, AgentEvent::User { .. }))
            .count();
        assert_eq!(users, 1);
    }

    /// A mode the agent changes on its own lands on the option it put in the `mode` category, and
    /// leaves every other option alone.
    #[test]
    fn a_mode_the_agent_changes_itself_moves_only_the_mode_option() {
        let (agent, _rx) = idle_agent();
        agent.set_config_options(vec![
            ConfigOption {
                id: "mode".into(),
                name: "Mode".into(),
                description: None,
                category: Some("mode".into()),
                next_turn: false,
                kind: ConfigKind::Select {
                    current: "default".into(),
                    choices: vec![],
                },
            },
            ConfigOption {
                id: "model".into(),
                name: "Model".into(),
                description: None,
                category: Some("model".into()),
                next_turn: false,
                kind: ConfigKind::Select {
                    current: "sonnet".into(),
                    choices: vec![],
                },
            },
        ]);

        agent.set_current_mode("plan");

        let stored = agent.inner.lock().unwrap().config.clone();
        let current = |id: &str| match &stored.iter().find(|o| o.id == id).unwrap().kind {
            ConfigKind::Select { current, .. } => current.clone(),
            other => panic!("expected a select, got {other:?}"),
        };
        assert_eq!(current("mode"), "plan");
        assert_eq!(current("model"), "sonnet");
    }
}

/// A working agent's line: its words, and the kind of work they name (`PaneStatus::Working`'s
/// `phase`) when they say what it is doing now, none when they are its own reply.
pub type Note = (String, Option<&'static str>);

/// What the agent is doing in its running turn, in one line: its latest finished reply, else the
/// call it runs, "Thinking", "Writing the reply" or "Waiting for the model". A reply still
/// streaming is not read, so the line changes once per step and not once per chunk.
fn working_note(events: &VecDeque<StampedEvent>) -> Option<Note> {
    let mut turn = events.iter().rev().map(|e| &e.event).take_while(|e| !matches!(e, AgentEvent::TurnStart { .. }));
    let Some(last) = turn.next() else { return events.back().map(|_| ("Waiting for the model".to_owned(), Some("model"))) };
    let rest: Vec<&AgentEvent> = turn.collect();
    let reply = rest.iter().find_map(|e| match e {
        AgentEvent::Text { text } => Some(text.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty()),
        _ => None,
    });
    let call = || std::iter::once(last).chain(rest.iter().copied()).find_map(|e| match e {
        AgentEvent::ToolCall { title, tool_kind, .. } => Some((title.clone(), tool_phase(tool_kind))),
        _ => None,
    });
    if let Some(reply) = reply {
        return Some((reply.chars().take(240).collect(), None));
    }
    let (words, phase) = match last {
        AgentEvent::Text { .. } => ("Writing the reply".to_owned(), "writing"),
        AgentEvent::Thought { .. } => ("Thinking".to_owned(), "thinking"),
        AgentEvent::ToolCall { .. } | AgentEvent::ToolUpdate { .. } => call().unwrap_or_else(|| ("Working".to_owned(), "look")),
        _ => ("Waiting for the model".to_owned(), "model"),
    };
    Some((words.chars().take(240).collect(), Some(phase)))
}

/// The colour family of a call, as the chat's live line groups them.
fn tool_phase(tool_kind: &str) -> &'static str {
    match tool_kind {
        "execute" => "run",
        "edit" | "delete" | "move" => "edit",
        "fetch" | "mcp" => "net",
        "subagent" | "skill" => "agent",
        _ => "look",
    }
}

#[cfg(test)]
mod note_tests {
    use super::*;

    fn events(list: Vec<AgentEvent>) -> VecDeque<StampedEvent> {
        list.into_iter().map(StampedEvent::unstamped).collect()
    }

    #[test]
    fn a_turn_reads_as_waiting_then_its_call_then_its_finished_reply() {
        let start = AgentEvent::TurnStart { turn: 1 };
        let call = AgentEvent::ToolCall { id: "t".into(), title: "Run cargo test".into(), tool_kind: "execute".into(), status: "pending".into(), content: vec![], detail: None };
        let note = |list: Vec<AgentEvent>| working_note(&events(list)).map(|(words, phase)| (words, phase));
        assert_eq!(note(vec![start.clone()]), Some(("Waiting for the model".into(), Some("model"))));
        assert_eq!(note(vec![start.clone(), call.clone()]), Some(("Run cargo test".into(), Some("run"))));
        let text = AgentEvent::Text { text: "Done  with\nthe change.".into() };
        assert_eq!(note(vec![start.clone(), text.clone()]), Some(("Writing the reply".into(), Some("writing"))));
        assert_eq!(note(vec![start, text, call]), Some(("Done with the change.".into(), None)));
    }
}
