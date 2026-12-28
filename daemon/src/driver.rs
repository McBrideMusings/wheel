//! The agent interface: what an agent pane needs from the program behind it, and nothing about
//! which program that is. A [`Launch`] starts one agent process in one conversation. The
//! [`DriverHandle`] it returns takes prompts, cancels, permission answers and option changes; its event
//! stream carries the reply as it streams, tool calls, the permission requests the agent raises,
//! how full its context window is and the end of each turn, and ends with [`DriverEvent::Exited`]
//! when the process does. Dropping the [`DriverHandle`] kills the process and everything it started.
//!
//! Claude Code ([`crate::claude`]), Codex ([`crate::codex`]) and pi ([`crate::pi`]) are the programs
//! behind it.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use wheel_proto::{AgentPermissions, ConfigOption, ContextUse, PermOption, AgentEvent};

use crate::claude::History;
use crate::resume::Harness;

/// Which conversation a process starts in, by the agent's own id for it.
#[derive(Clone, Debug, PartialEq)]
pub enum Conversation {
    /// A fresh conversation under this id.
    New(String),
    /// A past conversation the agent keeps.
    Resume(String),
    /// A new conversation that copies `from` through its first `turns` turns (a turn is one
    /// prompt and everything the agent did after it). The agent's own fork does the copying, and
    /// the copy is the conversation under `id`, which Claude Code is told to use and Codex
    /// replaces with the id it reports.
    Fork { from: String, turns: usize, id: String },
}

impl Conversation {
    pub fn id(&self) -> &str {
        match self {
            Conversation::New(id) | Conversation::Resume(id) => id,
            Conversation::Fork { from, .. } => from,
        }
    }

    /// The same kind of start under the id the agent chose for it. A fork is under that id a
    /// conversation of its own, which later starts resume.
    pub fn named(&self, id: String) -> Conversation {
        match self {
            Conversation::New(_) => Conversation::New(id),
            Conversation::Resume(_) | Conversation::Fork { .. } => Conversation::Resume(id),
        }
    }
}

/// How one agent process starts.
pub struct Launch {
    /// Which program `command` is.
    pub agent: Harness,
    /// The program, and any arguments of its own before the ones the driver adds.
    pub command: String,
    pub cwd: PathBuf,
    /// The agent's configuration directory (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`,
    /// `PI_CODING_AGENT_DIR`), when it is not the one the daemon's environment names.
    pub config_dir: Option<PathBuf>,
    /// Added to the agent's instructions: how to use Wheel (`crate::brief`).
    pub brief: Option<String>,
    /// Added to the process's environment: where `wheel` reaches the daemon, and the pane.
    pub env: Vec<(String, String)>,
    pub conversation: Conversation,
    /// The model to run, in the agent's own words; None leaves the agent's default.
    pub model: Option<String>,
    /// The permission mode to start in, in the agent's own terms, and Codex's sandbox; a field
    /// left unset leaves the agent's default.
    pub permissions: AgentPermissions,
    /// What each turn carries while voice mode talks to this agent; Claude and Codex read it.
    pub voice: std::sync::Arc<VoiceContext>,
    /// This process is a voice agent (ADR-0059): `brief` replaces the agent's own instructions,
    /// it has no tools, no settings, hooks or MCP servers of its own, and its conversation is
    /// never saved.
    pub voice_agent: bool,
    /// The directory panes' uploads go under (`crate::uploads`), which the agent may read without
    /// asking: it lies outside `cwd`, and the paths of files the phone sends point into it.
    pub uploads: Option<PathBuf>,
}

/// The hidden context of the agent voice mode talks to (ADR-0055).
#[derive(Debug, Default)]
pub struct VoiceContext {
    on: std::sync::atomic::AtomicBool,
    /// What the person heard of a reply they stopped, for the next turn.
    heard: std::sync::Mutex<Option<String>>,
}

impl VoiceContext {
    pub fn set(&self, on: bool) {
        self.on.store(on, std::sync::atomic::Ordering::SeqCst);
        if !on {
            self.heard.lock().unwrap().take();
        }
    }

    pub fn set_heard(&self, heard: String) {
        *self.heard.lock().unwrap() = Some(heard);
    }

    /// Put back what a turn the agent refused took, unless something newer was heard since.
    pub fn restore_heard(&self, heard: String) {
        self.heard.lock().unwrap().get_or_insert(heard);
    }

    /// The voice line while voice mode is on, and, once, what was heard of a stopped reply.
    pub fn take_turn(&self) -> Option<(&'static str, Option<String>)> {
        if !self.on.load(std::sync::atomic::Ordering::SeqCst) {
            return None;
        }
        Some((crate::claude::VOICE_LINE, self.heard.lock().unwrap().take()))
    }
}

/// What the agent is told of a reply the person stopped: `heard` is the last sentence read to them.
pub fn heard_note(heard: &str) -> String {
    match heard {
        "" => "The person stopped your last answer before any full sentence of it had been read to them. Do not assume they heard it.".to_owned(),
        heard => format!("The person stopped your last answer part way through hearing it. The last sentence read to them was: \"{heard}\" Do not assume they heard anything after it."),
    }
}

pub const CLAUDE_VOICE_MODEL: &str = "haiku";
pub const CODEX_VOICE_MODEL: &str = "gpt-6.1-terra";

/// The model `agent` runs its voice agent on unless the person picked another, in the agent's own
/// words; none when it has no voice mode (ADR-0059).
pub fn voice_model(agent: Harness) -> Option<&'static str> {
    match agent {
        Harness::Claude => Some(CLAUDE_VOICE_MODEL),
        Harness::Codex => Some(CODEX_VOICE_MODEL),
        Harness::Pi => None,
    }
}

/// Codex's sandbox values.
pub const CODEX_SANDBOXES: [&str; 3] = ["read-only", "workspace-write", "danger-full-access"];

/// Refuse a permission mode or sandbox `agent` does not have, naming the ones it does.
pub fn check_permissions(
    agent: Harness,
    permission_mode: Option<&str>,
    sandbox: Option<&str>,
) -> Result<(), String> {
    let (modes, sandboxes): (Vec<&str>, Vec<&str>) = match agent {
        Harness::Claude => (crate::claude::start_modes(), Vec::new()),
        Harness::Codex => (crate::codex::policy_names(), CODEX_SANDBOXES.to_vec()),
        Harness::Pi => (crate::pi::modes(), Vec::new()),
    };
    let check = |what: &str, value: Option<&str>, valid: &[&str]| match value {
        Some(_) if valid.is_empty() => Err(format!("{} has no {what}", agent.title())),
        Some(v) if !valid.contains(&v) => Err(format!(
            "{} does not take {what} {v}; it takes {}",
            agent.title(),
            valid.join(", ")
        )),
        _ => Ok(()),
    };
    if !(agent == Harness::Codex && permission_mode.is_some_and(crate::codex::valid_policy)) {
        check("permission mode", permission_mode, &modes)?;
    }
    check("sandbox", sandbox, &sandboxes)
}

/// Where a `set_option` is answered.
pub type OptionReply = oneshot::Sender<Result<(), String>>;

/// What an agent process tells its agent.
#[derive(Debug)]
pub enum DriverEvent {
    /// The process is up and in its conversation; `options` are the controls it offers.
    /// `conversation` is the agent's own id for it when the agent chose one, which is the case when
    /// it was not told one to use; `history` is what a resumed conversation held, when the agent
    /// hands that over rather than leaving it in a store wheel reads.
    Ready {
        options: Vec<ConfigOption>,
        conversation: Option<String>,
        history: Option<History>,
    },
    /// Part of the conversation as a client draws it: text, a thought, a tool call or its update,
    /// a plan.
    Transcript(AgentEvent),
    /// The agent asks to run a tool. `request` is the agent's id for the question, which
    /// [`DriverInput::answer`] takes back.
    Permission {
        request: String,
        title: String,
        tool_call: Option<String>,
        options: Vec<PermOption>,
        why: wheel_proto::PermWhy,
    },
    /// How full the conversation's context window is; `None` when the agent has no figure, as pi
    /// has none right after compaction, which clears what was shown.
    Context(Option<ContextUse>),
    /// The agent changed its own mode, leaving plan mode, say.
    Mode(String),
    /// The slash commands the agent accepts, by name, as it lists them when it starts.
    Commands(Vec<String>),
    /// The agent moved its running process into a fresh conversation, as `/clear` does; `id` is
    /// its id for the new one. The transcript so far no longer belongs to the conversation.
    Conversation { id: String },
    /// What the agent said about an MCP server after asking to use it: the request gating tool
    /// call `tool_call` now reads `mcp`.
    McpFacts { tool_call: String, mcp: wheel_proto::PermMcp },
    /// The agent changed its controls on its own.
    Options(Vec<ConfigOption>),
    /// The agent took a [`DriverInput::set_option`]; `options` is the whole list after it. It comes
    /// among the events, not on `reply`, so a list read before the change can never replace it.
    OptionSet { options: Vec<ConfigOption>, reply: OptionReply },
    /// The agent began a turn no prompt of wheel's started, as Claude Code does when a subagent or
    /// a background task finishes. Its end arrives as `TurnEnd` or `TurnFailed`.
    TurnStart,
    /// The background tasks the agent has running now, commands and subagents, whole each time
    /// the set or what is known about one changes; it works on after its turn ends while any runs.
    /// Their output is not here: a task names its output file, or arrives as `TaskOutput`.
    Tasks(Vec<wheel_proto::BackgroundTask>),
    /// Output the agent streamed for its running task `id`.
    TaskOutput { id: String, chunk: String },
    /// The agent said how its task `id` ended. It may say so before or after the task leaves
    /// `Tasks`.
    TaskEnded { id: String, end: wheel_proto::TaskEnd },
    /// The agent refused the message [`DriverInput::steer`] sent as `turn` (no turn was running to
    /// take it, say), or dropped it unread; it was not taken in and goes back to the queue.
    SteerRefused { turn: u64 },
    /// The agent took in the message [`DriverInput::steer`] sent as `turn`: it joins the turn
    /// running, or starts a turn of its own when that one had ended first.
    Steered { turn: u64 },
    /// The running turn is over; `stop_reason` is `end_turn`, `cancelled` or the agent's own reason.
    TurnEnd { stop_reason: String },
    /// The running turn ended in an error.
    TurnFailed { message: String },
    /// The running turn was cancelled before the agent took its prompt in: the agent's
    /// conversation holds nothing of the prompt, so it leaves the transcript.
    TurnDropped,
    /// The process ended: `None` when it exited cleanly, else why it stopped.
    Exited { error: Option<String> },
    /// The agent refused the start in a way every restart repeats (it does not offer the model
    /// asked for); its process is of no further use.
    Refused(String),
}

/// What an agent sends its agent process.
pub(crate) enum Input {
    /// `id` is new for each handoff, and a harness that takes one stores the message under it.
    Prompt { id: String, text: String },
    /// A message written while a turn runs, for an agent that takes input mid-turn.
    Steer { turn: u64, id: String, text: String },
    /// Take back steered messages the agent has not taken in yet.
    Withdraw { turns: Vec<u64> },
    /// Make a steered message the agent has not taken in yet interrupt the running turn.
    /// `id` is the one it is stored under if this sends it again.
    SendNow { turn: u64, id: String },
    Cancel,
    /// `choice` is the option id the person picked, or none when the request was withdrawn.
    /// `message` is what a refusal tells the agent, when wheeld refused by a rule.
    Answer {
        request: String,
        choice: Option<String>,
    },
    SetOption {
        id: String,
        value: String,
        reply: OptionReply,
    },
    /// Stop the running background task `id`.
    StopTask {
        id: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
}

/// The sending half of an agent process, cheap to clone into a task that answers for it later.
#[derive(Clone)]
pub struct DriverInput(pub(crate) mpsc::UnboundedSender<Input>);

impl DriverInput {
    fn put(&self, input: Input) -> Result<(), String> {
        self.0
            .send(input)
            .map_err(|_| "the agent process has stopped".to_string())
    }

    /// Start a turn with `text`. The agent runs one turn at a time; the agent sends the next
    /// only once this one has ended.
    pub fn prompt(&self, id: String, text: String) -> Result<(), String> {
        self.put(Input::Prompt { id, text })
    }

    /// Hand the agent `text` while a turn runs, as its terminal does when a message is typed
    /// mid-turn: the agent takes it in after the tool call it is on, into the same turn, and
    /// answers both with one `TurnEnd`. It reports taking it in as `Steered { turn }`. Only for a
    /// handle whose `steers` is true.
    pub fn steer(&self, turn: u64, id: String, text: String) -> Result<(), String> {
        self.put(Input::Steer { turn, id, text })
    }

    /// Take back the steered messages of `turns` the agent has not taken in; a turn it already
    /// took in, or never got, is left as it is.
    pub fn withdraw(&self, turns: Vec<u64>) -> Result<(), String> {
        self.put(Input::Withdraw { turns })
    }

    /// Have the steered message of `turn` run at once, unless the agent already took it in: it
    /// interrupts the running turn, as the agent's terminal does for a message sent with its force
    /// key.
    pub fn send_now(&self, turn: u64, id: String) -> Result<(), String> {
        self.put(Input::SendNow { turn, id })
    }

    /// Stop the running turn; it still ends with a `TurnEnd`.
    pub fn cancel(&self) -> Result<(), String> {
        self.put(Input::Cancel)
    }

    /// Answer permission request `request` with the option the person picked, or withdraw it.
    pub fn answer(&self, request: String, choice: Option<String>) -> Result<(), String> {
        self.put(Input::Answer { request, choice })
    }

    /// Stop the running background task `id`. The answer says whether the agent took the request;
    /// the task's end arrives as `TaskEnded` and its leaving `Tasks`.
    pub async fn stop_task(&self, id: String) -> Result<(), String> {
        let (reply, answer) = oneshot::channel();
        self.put(Input::StopTask { id, reply })?;
        answer
            .await
            .map_err(|_| "the agent process stopped before it answered".to_string())?
    }

    /// Change one option. A refusal is sent on `reply`; a change arrives as `OptionSet`, whose
    /// `reply` the reader of the events answers once it holds the new list.
    pub fn set_option(&self, id: String, value: String, reply: OptionReply) -> Result<(), String> {
        self.put(Input::SetOption { id, value, reply })
    }
}

/// One running agent process.
pub struct DriverHandle {
    pub input: DriverInput,
    pub events: mpsc::UnboundedReceiver<DriverEvent>,
    /// Whether the agent takes a message while a turn runs ([`DriverInput::steer`]). Codex and pi
    /// run one turn at a time, so a message for them waits in the queue until the turn ends.
    pub steers: bool,
    /// Whether a steered message the agent has not taken in yet can be taken back
    /// ([`DriverInput::withdraw`]). Only then is a message steered the moment it is sent; without
    /// it a message waits in the queue, where Remove and Edit work, until Send now steers it.
    pub withdraws: bool,
    /// Whether the agent stops one background task on request ([`DriverInput::stop_task`]).
    pub stops_tasks: bool,
    /// Kills the process group when the agent is dropped.
    pub(crate) _group: ProcessGroup,
}

/// Start an agent process.
pub fn launch(launch: Launch) -> Result<DriverHandle, String> {
    match launch.agent {
        Harness::Claude => crate::claude::launch(launch),
        Harness::Codex => crate::codex::launch(launch),
        Harness::Pi => crate::pi::launch(launch),
    }
}

/// An agent process just started: its pipes, and the last line it wrote to stderr.
pub(crate) struct Process {
    pub pid: u32,
    pub child: tokio::process::Child,
    pub stdin: tokio::process::ChildStdin,
    pub stdout: BufReader<tokio::process::ChildStdout>,
    pub last_error: Arc<Mutex<String>>,
}

/// Start `launch.command` with `args` after its own arguments, as the leader of a process group
/// of its own, in `launch.cwd`, with the configuration directory in `home_var` and `launch.env`.
pub(crate) fn spawn(launch: &Launch, args: Vec<String>, home_var: &str) -> Result<Process, String> {
    let mut words = crate::claude::words(&launch.command).into_iter();
    let program = words
        .next()
        .ok_or_else(|| "the agent command is empty".to_string())?;
    // Found here: std forks wheeld to search a PATH the launch sets.
    let path = match launch.env.iter().rev().find(|(key, _)| key == "PATH") {
        Some((_, path)) => path.into(),
        None => std::env::var_os("PATH").unwrap_or_default(),
    };
    let found = crate::posix_spawn::resolve(&program, path, &launch.cwd)
        .ok_or_else(|| format!("could not start {program}: {}", std::io::Error::from_raw_os_error(libc::ENOENT)))?;
    let mut command = tokio::process::Command::new(found);
    command
        .arg0(&program)
        .args(words)
        .args(args)
        .current_dir(&launch.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    if let Some(dir) = &launch.config_dir {
        command.env(home_var, dir);
    }
    // A pane learns its space from the daemon, never from an inherited variable.
    command.env_remove("WHEEL_SPACE");
    command.env_remove("WHEEL_SPACE_DIR");
    if launch.voice_agent {
        // No pane at all: with no `WHEEL_ENV`, Wheel's `claude` wrapper adds no pane's brief,
        // plugin or settings.
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("WHEEL_") {
                command.env_remove(key);
            }
        }
    }
    for (key, value) in &launch.env {
        command.env(key, value);
    }
    // Naming the default folder in the variable is a different Keychain login from leaving it unset.
    if launch.config_dir.as_deref().is_some_and(|dir| crate::resume::is_default_home(home_var, dir)) {
        command.env_remove(home_var);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not start {program}: {e}"))?;
    let pid = child.id().ok_or("the agent exited as it started")?;
    tracing::info!(pid, %program, conversation = ?launch.conversation, cwd = %launch.cwd.display(), config_dir = ?launch.config_dir, "agent process started");
    let stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let stderr = child.stderr.take().ok_or("no stderr")?;
    let last_error = Arc::new(Mutex::new(String::new()));
    let stderr_seen = last_error.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            tracing::info!(pid, line = %line, "agent stderr");
            if !line.trim().is_empty() {
                *stderr_seen.lock().unwrap() = line;
            }
        }
    });
    Ok(Process {
        pid,
        child,
        stdin,
        stdout: BufReader::new(stdout),
        last_error,
    })
}

/// Why an agent process ended: `failed` when this side gave up on it, else its exit status with the
/// last line it wrote to stderr. `None` when it exited cleanly.
pub(crate) async fn exit_error(
    mut child: tokio::process::Child,
    failed: Option<String>,
    last_error: &Mutex<String>,
) -> Option<String> {
    // A process this side gave up on may still be running.
    if failed.is_some() {
        let _ = child.start_kill();
    }
    let status = child.wait().await;
    match (failed, status) {
        (Some(e), _) => Some(e),
        (None, Ok(status)) if status.success() => None,
        (None, Ok(status)) => {
            use std::os::unix::process::ExitStatusExt;
            // A shell reports a signal death as 128 plus the signal, and so do agents that catch
            // the signal and exit; the last stderr line says nothing about either.
            let signal = status.signal().or_else(|| {
                status
                    .code()
                    .filter(|code| [129, 130, 131, 134, 137, 139, 141, 143].contains(code))
                    .map(|code| code - 128)
            });
            if let Some(signal) = signal {
                return Some(format!("the agent was killed ({})", signal_name(signal)));
            }
            let said = last_error.lock().unwrap().clone();
            Some(match (status.code(), said.is_empty()) {
                (Some(code), true) => format!("the agent exited with status {code}"),
                (Some(code), false) => format!("the agent exited with status {code}: {said}"),
                (None, _) => "the agent stopped without an exit status".to_string(),
            })
        }
        (None, Err(e)) => Some(format!("waiting for the agent failed: {e}")),
    }
}

fn signal_name(signal: i32) -> String {
    match signal {
        libc::SIGHUP => "SIGHUP".into(),
        libc::SIGINT => "SIGINT".into(),
        libc::SIGQUIT => "SIGQUIT".into(),
        libc::SIGABRT => "SIGABRT".into(),
        libc::SIGKILL => "SIGKILL".into(),
        libc::SIGSEGV => "SIGSEGV".into(),
        libc::SIGPIPE => "SIGPIPE".into(),
        libc::SIGTERM => "SIGTERM".into(),
        other => format!("signal {other}"),
    }
}

/// A process group, killed when this is dropped: the agent and every tool it started.
pub(crate) struct ProcessGroup(pub(crate) u32);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        // The group id is the agent's pid: it is started as the leader of a group of its own.
        crate::procs::kill_group(self.0 as libc::pid_t);
        tracing::info!(pid = self.0, "agent process group killed");
    }
}

#[cfg(test)]
mod exit_tests {
    use super::*;

    async fn exit_of(script: &str) -> Option<String> {
        let child = tokio::process::Command::new("/bin/sh")
            .args(["-c", script])
            .spawn()
            .unwrap();
        exit_error(child, None, &Mutex::new("a trust warning".into())).await
    }

    #[tokio::test]
    async fn a_signal_death_is_named_not_blamed_on_the_last_stderr_line() {
        assert_eq!(
            exit_of("kill -TERM $$").await.as_deref(),
            Some("the agent was killed (SIGTERM)")
        );
        assert_eq!(
            exit_of("exit 143").await.as_deref(),
            Some("the agent was killed (SIGTERM)")
        );
        assert_eq!(
            exit_of("exit 3").await.as_deref(),
            Some("the agent exited with status 3: a trust warning")
        );
    }
}

/// The options that answer a question an agent put to the person: one per choice, with its
/// description, id `pick:<index>` and kind `answer`, then Skip, which refuses the question.
pub(crate) fn question_options(choices: impl IntoIterator<Item = (String, Option<String>)>) -> Vec<PermOption> {
    let mut options: Vec<PermOption> = choices
        .into_iter()
        .enumerate()
        .map(|(i, (name, description))| PermOption {
            id: format!("pick:{i}"),
            name,
            kind: "answer".into(),
            description: description.filter(|d| !d.trim().is_empty()),
        })
        .collect();
    options.push(PermOption { id: "deny".into(), name: "Skip".into(), kind: "reject_once".into(), description: None });
    options
}

/// The index of the choice an answer to [`question_options`] picked; none for Skip or a withdrawn
/// request.
pub(crate) fn picked(choice: Option<&str>) -> Option<usize> {
    choice?.strip_prefix("pick:")?.parse().ok()
}

#[cfg(test)]
mod question_tests {
    use super::*;

    #[test]
    fn a_question_offers_each_choice_then_skip_and_a_pick_names_its_index() {
        let options = question_options([("Red".to_string(), Some("Warm".to_string())), ("Blue".to_string(), Some(" ".to_string()))]);
        let offered: Vec<(&str, &str, &str, Option<&str>)> = options
            .iter()
            .map(|o| (o.id.as_str(), o.name.as_str(), o.kind.as_str(), o.description.as_deref()))
            .collect();
        assert_eq!(
            offered,
            [
                ("pick:0", "Red", "answer", Some("Warm")),
                ("pick:1", "Blue", "answer", None),
                ("deny", "Skip", "reject_once", None),
            ]
        );
        assert_eq!(picked(Some("pick:1")), Some(1));
        assert_eq!(picked(Some("deny")), None);
        assert_eq!(picked(None), None);
    }
}
