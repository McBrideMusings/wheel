//! The agent interface ([`crate::driver`]) over Claude Code itself: one `claude --print` process
//! per conversation, talking stream-json on its stdin and stdout.
//!
//! A prompt is one stdin line `{"type":"user","message":{"role":"user","content":…}}`. Stdout
//! carries `stream_event` lines (the reply and thinking as they stream), `assistant` lines (whole
//! messages, whose `tool_use` blocks become tool calls), `user` lines (tool results), `system`
//! lines (`init` names the model, `status` a mode change), and one `result` per turn with its
//! usage. A permission prompt arrives as a `control_request` of subtype `can_use_tool` and is
//! answered with a `control_response` saying `allow` or `deny`; the host's own requests
//! (`initialize`, `interrupt`, `set_permission_mode`, `set_model`) go the other way.
//!
//! Claude Code keeps every conversation in `<config dir>/projects/<cwd>/<id>.jsonl`, which is also
//! where a conversation's history, and the list of past conversations, are read from here.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use wheel_proto::{
    ConfigChoice, ConfigKind, ConfigOption, ContextUse, ConversationInfo, PermOption, PlanItem,
    AgentEvent, ToolContent,
};

use crate::driver::{
    self, DriverHandle, DriverEvent, DriverInput, Conversation, Input, Launch, OptionReply, Process, ProcessGroup,
};
use crate::resume::{between_turns, claude_project_dir, Harness};

/// Tools the agent runs without asking, and the ones it never runs unasked: `wheel` itself is
/// Wheel's own surface, except for answering a permission request, which is the person's.
const ALLOWED: &str = "Bash(wheel:*)";
const DISALLOWED: &str = "Bash(wheel perm answer:*)";

/// The permission modes the `mode` control offers, in order, with their names.
const MODES: [(&str, &str); 5] = [
    ("default", "Default"),
    ("acceptEdits", "Accept edits"),
    ("plan", "Plan"),
    ("auto", "Auto"),
    ("dontAsk", "Don't ask"),
];

/// Claude Code's `--permission-mode` values a pane can start in: the modes the `mode` control
/// offers, plus `bypassPermissions`, which only a start can choose.
pub(crate) fn start_modes() -> Vec<&'static str> {
    let mut modes: Vec<&str> = MODES.iter().map(|(v, _)| *v).collect();
    modes.push("bypassPermissions");
    modes
}

/// The options a permission request offers. `wheel perm answer <id> allow|deny` picks them by
/// kind. "Always allow" is offered when Claude Code suggests rules that would stop it asking again,
/// and answering with it hands those rules back.
fn perm_options(always: bool) -> Vec<PermOption> {
    let option = |id: &str, name: &str, kind: &str| PermOption {
        id: id.into(),
        name: name.into(),
        kind: kind.into(),
        description: None,
    };
    let mut options = vec![option("allow", "Allow", "allow_once")];
    if always {
        options.push(option("allow_always", "Always allow", "allow_always"));
    }
    options.push(option("deny", "Deny", "reject_once"));
    options
}

/// A question the agent put to the person with `AskUserQuestion`, waiting on one answer. The
/// tool's input holds up to four questions; they are asked one after another, each as its own
/// request, and the tool call is answered once the last has an answer.
struct Ask {
    /// The id of the agent's `can_use_tool` request, which the one final response answers.
    control: String,
    /// The tool's input, which the final response hands back with the answers added.
    input: Value,
    /// The answers so far: each question's text and the label of the option picked.
    answers: serde_json::Map<String, Value>,
    /// The index of the question now waiting.
    at: usize,
    tool_call: Option<String>,
}

/// The request that asks question `ask.at`: its text is the reason, each option's label a choice
/// (id `pick:<index>`, kind `answer`) with its description, and Skip refuses the whole tool call.
fn question_request(ask: &Ask, id: &str) -> Option<DriverEvent> {
    let question = &ask.input["questions"][ask.at];
    let text = question["question"].as_str()?;
    let choices = question["options"].as_array()?.iter().map(|option| {
        Some((option["label"].as_str()?.to_string(), option["description"].as_str().map(String::from)))
    });
    Some(DriverEvent::Permission {
        request: id.to_string(),
        title: text.to_string(),
        tool_call: ask.tool_call.clone(),
        options: driver::question_options(choices.collect::<Option<Vec<_>>>()?),
        why: wheel_proto::PermWhy {
            reason: question["header"].as_str().map(String::from),
            ..Default::default()
        },
    })
}

/// The permission updates an "Always allow" hands back: Claude Code's own suggestions when it sent
/// any, else one rule Wheel builds for this agent. For `Bash` the rule covers the command's first
/// word (`Bash(ls:*)`); any other tool gets a rule for the whole tool. A `Bash` call with no
/// command gets none, since a rule for all of `Bash` would allow everything.
fn always_updates(tool: &str, input: &Value, suggestions: &Value) -> Value {
    if suggestions.as_array().is_some_and(|s| !s.is_empty()) {
        return suggestions.clone();
    }
    let rule = if tool == "Bash" {
        let command = input_str(input, "command");
        // A leading `FOO=1` is an environment assignment, not the program.
        let Some(first) = words(command).into_iter().find(|w| !w.contains('=')) else {
            return json!([]);
        };
        json!({"toolName": tool, "ruleContent": format!("{first}:*")})
    } else {
        json!({"toolName": tool})
    };
    json!([{"type": "addRules", "rules": [rule], "behavior": "allow", "destination": "session"}])
}

/// The rules in permission updates as Claude Code writes them: `Bash(ls:*)`, `Edit`.
fn rule_names(updates: &Value) -> Option<String> {
    let names: Vec<String> = updates
        .as_array()?
        .iter()
        .flat_map(|u| u["rules"].as_array().into_iter().flatten())
        .filter_map(|r| {
            let tool = r["toolName"].as_str()?;
            Some(match r["ruleContent"].as_str() {
                Some(content) => format!("{tool}({content})"),
                None => tool.to_string(),
            })
        })
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// A command line split into words the way a shell would: quotes group, a backslash escapes.
pub(crate) fn words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') | (None, '\\') => {
                if let Some(next) = chars.next() {
                    word.get_or_insert_with(String::new).push(next);
                }
            }
            (Some(_), c) => word.get_or_insert_with(String::new).push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_with(String::new);
            }
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            (None, c) => word.get_or_insert_with(String::new).push(c),
        }
    }
    words.extend(word);
    words
}

/// The arguments the driver adds after the command's own.
fn arguments(launch: &Launch, fork_at: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    if launch.voice_agent {
        // No built-in tools, MCP servers, slash commands, settings or hooks, and nothing saved: on
        // a real `claude` this starts with about 4,500 input tokens and streams within a second.
        args.extend(
            ["--tools", "", "--strict-mcp-config", "--disable-slash-commands", "--setting-sources", "", "--no-session-persistence"]
                .map(String::from),
        );
    } else if launch.brief.is_some() {
        args.extend(["--allowedTools".into(), ALLOWED.into()]);
        args.extend(["--disallowedTools".into(), DISALLOWED.into()]);
    }
    args.extend(
        [
            "--print",
            "--verbose",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            // Each user message comes back as it is taken in, which is how a steered one is known
            // to have been.
            "--replay-user-messages",
            "--permission-prompts",
            "host",
            "--permission-prompt-tool",
            "stdio",
        ]
        .map(String::from),
    );
    if let Some(mode) = &launch.permissions.permission_mode {
        args.extend(["--permission-mode".into(), mode.clone()]);
    }
    match &launch.conversation {
        Conversation::New(id) => args.extend(["--session-id".into(), id.clone()]),
        Conversation::Resume(id) => args.extend(["--resume".into(), id.clone()]),
        // Claude Code copies the conversation into a new one under an id it reports. With a
        // message to stop at, the copy ends there; without, it holds everything.
        Conversation::Fork { from, id, .. } => {
            args.extend([
                "--resume".into(),
                from.clone(),
                "--fork-session".into(),
                "--session-id".into(),
                id.clone(),
            ]);
            if let Some(at) = fork_at {
                args.extend(["--resume-session-at".into(), at.into()]);
            }
        }
    }
    // Claude Code asks before reading a file outside its directories; an uploaded file is the
    // person's own, sent for the agent to read. It must exist when the agent starts to count.
    if let (Some(dir), false) = (&launch.uploads, launch.voice_agent) {
        args.extend(["--add-dir".into(), dir.display().to_string()]);
    }
    if let Some(model) = &launch.model {
        args.extend(["--model".into(), model.clone()]);
    }
    // Claude Code allows fast mode in a session like this one only when the key is set at launch.
    // A second `--settings` replaces the first whole, so a command that passes its own keeps it.
    let own_settings = words(&launch.command).iter().any(|w| w == "--settings" || w.starts_with("--settings="));
    if !launch.voice_agent && !own_settings {
        args.extend(["--settings".into(), r#"{"fastMode":false}"#.into()]);
    }
    if let Some(brief) = &launch.brief {
        let flag = if launch.voice_agent { "--system-prompt" } else { "--append-system-prompt" };
        args.extend([flag.into(), brief.clone()]);
    }
    args
}

/// Start `claude --print` for `launch`.
pub fn launch(launch: Launch) -> Result<DriverHandle, String> {
    let fork_at = match &launch.conversation {
        Conversation::Fork { from, turns, .. } => {
            let home = store(launch.config_dir.as_deref())
                .ok_or("the agent's configuration directory is not known")?;
            fork_point(&home, &launch.cwd, from, *turns)?
        }
        _ => None,
    };
    let Process {
        pid,
        child,
        stdin,
        stdout,
        last_error,
    } = driver::spawn(&launch, arguments(&launch, fork_at.as_deref()), "CLAUDE_CONFIG_DIR")?;
    let (input, inputs) = mpsc::unbounded_channel();
    let (events, events_rx) = mpsc::unbounded_channel();
    let driver = Driver {
        pid,
        stdin,
        events,
        model: launch.model.clone(),
        pending: HashMap::new(),
        next_request: 1,
        permissions: HashMap::new(),
        asks: HashMap::new(),
        options: Vec::new(),
        models: Vec::new(),
        env_model: env_model(&launch),
        fast_state: String::new(),
        fast_asked: false,
        in_turn: false,
        interrupted: false,
        streamed: HashMap::new(),
        streaming: None,
        calls: Calls::default(),
        background: Background::default(),
        last_usage: None,
        reset_from: None,
        steered: HashMap::new(),
        prompt: None,
        mcp: Default::default(),
        mcp_waiting: HashMap::new(),
        initialized: Value::Null,
        voice: launch.voice.clone(),
    };
    tokio::spawn(driver.run(stdout, inputs, child, last_error));
    Ok(DriverHandle {
        input: DriverInput(input),
        events: events_rx,
        steers: true,
        withdraws: true,
        stops_tasks: true,
        _group: ProcessGroup(pid),
    })
}

/// The id of the one hook this host registers: `UserPromptSubmit`, which carries the voice line.
const VOICE_HOOK: &str = "wheel_voice";

/// What each turn of the agent voice mode talks to carries as hidden context (ADR-0055).
pub(crate) const VOICE_LINE: &str = include_str!("voice.md");

/// The answer to the agent's `hook_callback` request: the voice line as the turn's added context
/// when `voice` is on and the hook is this host's, nothing otherwise.
fn hook_answer(request: &Value, voice: &crate::driver::VoiceContext) -> Value {
    if request["callback_id"] != VOICE_HOOK {
        return json!({});
    }
    let Some((line, note)) = voice.take_turn() else { return json!({}) };
    let context = match note {
        Some(heard) => format!("{line}\n{}", crate::driver::heard_note(&heard)),
        None => line.to_owned(),
    };
    json!({"hookSpecificOutput": {"hookEventName": "UserPromptSubmit", "additionalContext": context}})
}

/// A request this side sent the agent, waiting for its `control_response`.
enum Pending {
    Initialize,
    /// `get_settings`: the configured model and effort. The first answer makes the agent ready.
    Settings { starting: bool },
    Interrupt,
    /// `mcp_status`: the MCP servers and their tools.
    McpStatus,
    StopTask {
        id: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    SetOption {
        id: String,
        value: String,
        reply: OptionReply,
    },
    /// A steered message's withdrawal: the answer says whether the agent still held it.
    Withdraw { turn: u64 },
    /// A steered message pulled out of the agent's queue to be sent again as an interrupt, when the
    /// agent still held it.
    SendNow { turn: u64, id: String },
}

/// A message written to the agent mid-turn that it has not taken in yet.
struct Steered {
    /// The id the agent echoes when it takes the message in.
    uuid: String,
    text: String,
    /// The agent reported dropping it unread while a withdrawal or send-now was asking for it.
    dropped: bool,
}

/// The text and thoughts of one message that arrived as stream events, one entry per content
/// block by the block's index, and how many of the message's whole blocks have been seen.
#[derive(Default)]
struct Streamed {
    blocks: Vec<String>,
    seen: usize,
}

/// How a whole block compares with what its stream events carried.
#[derive(Debug, PartialEq)]
enum Rest<'a> {
    /// The stream carried all of it.
    Nothing,
    /// The stream carried the start; this is the end it left out.
    Missed(&'a str),
    /// The whole block is not the streamed text continued: it was rewritten after streaming.
    /// `streamed` is what the stream carried for it, which the whole block replaces.
    Revised { streamed: String },
}

impl Streamed {
    fn push(&mut self, index: usize, text: &str) {
        if self.blocks.len() <= index {
            self.blocks.resize(index + 1, String::new());
        }
        self.blocks[index].push_str(text);
    }

    /// Compare the next whole block (the message's blocks arrive in index order, one at a time,
    /// whatever their kind) with what streamed for the same index. Only a block the stream
    /// started is completed from the whole copy; one that differs is left as streamed, because
    /// sending it again shows the reader the same words twice.
    fn take_rest<'a>(&mut self, whole: &'a str) -> Rest<'a> {
        let have = self.blocks.get(self.seen).map_or("", String::as_str);
        self.seen += 1;
        if have.starts_with(whole) {
            Rest::Nothing
        } else if let Some(rest) = whole.strip_prefix(have) {
            Rest::Missed(rest)
        } else {
            Rest::Revised { streamed: have.to_string() }
        }
    }

    /// A whole block that is not text or a thought still takes its index.
    fn skip(&mut self) {
        self.seen += 1;
    }
}

/// One agent process's state, owned by the one task that reads its output and writes its input.
struct Driver {
    pid: u32,
    stdin: tokio::process::ChildStdin,
    events: mpsc::UnboundedSender<DriverEvent>,
    /// The model the process was started with, which `initialize` is checked against.
    model: Option<String>,
    pending: HashMap<String, Pending>,
    next_request: u64,
    /// Permission requests waiting on an answer, by the agent's request id, with the tool input
    /// an `allow` hands back and the rules an `allow_always` does.
    permissions: HashMap<String, (Value, Value)>,
    /// Questions waiting on an answer, by the request id they were put under (`<agent's id>#<n>`).
    asks: HashMap<String, Ask>,
    options: Vec<ConfigOption>,
    /// Each model choice's value and the model it resolves to.
    models: Vec<(String, String)>,
    /// `ANTHROPIC_MODEL` as the process sees it; it outranks the `model` setting.
    env_model: Option<String>,
    /// The last `fast_mode_state` reported on a model that has fast mode.
    fast_state: String,
    /// Whether fast mode was switched on here; `off` after that means the agent turned it off.
    fast_asked: bool,
    /// The `initialize` answer, which names each model's effort levels.
    initialized: Value,
    /// A prompt has been sent and its `result` has not arrived.
    in_turn: bool,
    /// The running turn was interrupted, so it ends as `cancelled`.
    interrupted: bool,
    /// Messages whose text arrived as stream events, with how much of it, so their whole copy is
    /// sent again only past what streamed.
    streamed: HashMap<String, Streamed>,
    /// The message the stream events now arriving belong to.
    streaming: Option<String>,
    /// The conversation's tool calls, for their results.
    calls: Calls,
    /// The background tasks running now, from Claude Code's task events and the calls that
    /// started them.
    background: Background,
    /// The model and the tokens of the last top-level request: the conversation as the model saw it.
    last_usage: Option<(String, u64)>,
    /// A `/clear` has started a new conversation, whose id is not known yet: the session id the
    /// reset message itself carried, which the first message of the new conversation differs from.
    reset_from: Option<String>,
    /// Messages written mid-turn that the agent has not taken in, by their turn.
    steered: HashMap<u64, Steered>,
    /// The id the running turn's prompt was sent under, until the agent echoes it back as taken in.
    prompt: Option<String>,
    /// Set while each turn carries the voice line (ADR-0055), read when the agent's
    /// `UserPromptSubmit` hook asks.
    voice: Arc<crate::driver::VoiceContext>,
    /// The MCP servers as the last `mcp_status` answer had them, without their configs.
    mcp: crate::mcp::Servers,
    /// MCP requests asked before the answer that describes their server, by tool call id: the
    /// tool's name, its input and the agent's label.
    mcp_waiting: HashMap<String, (String, Value, Option<String>)>,
}

impl Driver {
    async fn run(
        mut self,
        stdout: BufReader<tokio::process::ChildStdout>,
        mut inputs: mpsc::UnboundedReceiver<Input>,
        child: tokio::process::Child,
        last_error: Arc<Mutex<String>>,
    ) {
        let mut lines = stdout.lines();
        let mut failed = None;
        if let Err(e) = self
            .request(Pending::Initialize, json!({"subtype": "initialize", "hooks": {
                "UserPromptSubmit": [{"matcher": null, "hookCallbackIds": [VOICE_HOOK]}]
            }}))
            .await
        {
            failed = Some(e);
        }
        while failed.is_none() {
            tokio::select! {
                line = lines.next_line() => match line {
                    Ok(Some(line)) => {
                        if let Err(e) = self.output(&line).await {
                            failed = Some(e);
                        }
                    }
                    Ok(None) => break,
                    Err(e) => failed = Some(format!("reading the agent's output failed: {e}")),
                },
                input = inputs.recv() => match input {
                    Some(input) => {
                        if let Err(e) = self.input(input).await {
                            failed = Some(e);
                        }
                    }
                    // The agent dropped the agent; its process group is already killed.
                    None => return,
                },
            }
        }
        let error = driver::exit_error(child, failed, &last_error).await;
        tracing::info!(pid = self.pid, error = ?error, "agent process exited");
        let _ = self.events.send(DriverEvent::Exited { error });
    }

    fn emit(&self, event: DriverEvent) {
        let _ = self.events.send(event);
    }

    async fn write(&mut self, line: Value) -> Result<(), String> {
        let mut text = line.to_string();
        text.push('\n');
        self.stdin
            .write_all(text.as_bytes())
            .await
            .map_err(|e| format!("writing to the agent failed: {e}"))?;
        self.stdin
            .flush()
            .await
            .map_err(|e| format!("writing to the agent failed: {e}"))
    }

    /// Send the agent a control request of this side's.
    async fn request(&mut self, pending: Pending, request: Value) -> Result<(), String> {
        let id = format!("wheel-{}", self.next_request);
        self.next_request += 1;
        self.pending.insert(id.clone(), pending);
        self.write(json!({"type": "control_request", "request_id": id, "request": request}))
            .await
    }

    async fn input(&mut self, input: Input) -> Result<(), String> {
        match input {
            Input::Prompt { id: uuid, text } => {
                self.in_turn = true;
                self.interrupted = false;
                // Sent under an id so the agent's echo says whether it took the prompt in.
                self.prompt = Some(uuid.clone());
                self.write(json!({"type": "user", "uuid": uuid, "message": {"role": "user", "content": text}}))
                    .await
            }
            Input::Steer { turn, id, text } => {
                self.write_steered(turn, id, text, false).await
            }
            Input::Withdraw { turns } => {
                for turn in turns {
                    let Some(held) = self.steered.get(&turn) else {
                        continue;
                    };
                    let uuid = held.uuid.clone();
                    self.request_cancel(Pending::Withdraw { turn }, &uuid).await?;
                }
                Ok(())
            }
            Input::SendNow { turn, id } => {
                let Some(held) = self.steered.get(&turn) else {
                    return Ok(());
                };
                let uuid = held.uuid.clone();
                self.request_cancel(Pending::SendNow { turn, id }, &uuid).await
            }
            Input::Cancel => {
                if !self.in_turn || self.interrupted {
                    return Ok(());
                }
                self.interrupted = true;
                tracing::info!(pid = self.pid, "agent interrupted");
                self.request(Pending::Interrupt, json!({"subtype": "interrupt"}))
                    .await
            }
            Input::Answer { request, choice } => {
                if let Some(ask) = self.asks.remove(&request) {
                    return self.answer_question(ask, choice.as_deref()).await;
                }
                let Some((input, suggestions)) = self.permissions.remove(&request) else {
                    return Ok(());
                };
                let response = match choice.as_deref() {
                    Some("allow") => json!({"behavior": "allow", "updatedInput": input}),
                    Some("allow_always") => {
                        json!({"behavior": "allow", "updatedInput": input, "updatedPermissions": suggestions})
                    }
                    Some(_) => json!({"behavior": "deny", "message": "The person denied this."}),
                    None => json!({"behavior": "deny", "message": "The request was withdrawn."}),
                };
                self.write(json!({"type": "control_response", "response": {"subtype": "success", "request_id": request, "response": response}}))
                    .await
            }
            Input::SetOption { id, value, reply } => {
                let request = match option_request(&self.options, &id, &value) {
                    Ok(request) => request,
                    Err(e) => {
                        let _ = reply.send(Err(e));
                        return Ok(());
                    }
                };
                self.request(Pending::SetOption { id, value, reply }, request)
                    .await
            }
            Input::StopTask { id, reply } => {
                tracing::info!(pid = self.pid, task = %id, "stopping background task");
                let request = json!({"subtype": "stop_task", "task_id": id});
                self.request(Pending::StopTask { id, reply }, request).await
            }
        }
    }

    /// Write a user message the agent takes in mid-turn, under a new id it echoes back. `now` has
    /// the agent abort what it is doing and run the message first.
    async fn write_steered(&mut self, turn: u64, uuid: String, text: String, now: bool) -> Result<(), String> {
        let mut message = json!({
            "type": "user",
            "uuid": uuid,
            "message": {"role": "user", "content": text},
        });
        if now {
            message["priority"] = json!("now");
            // The turn it aborts ends as a stop, as with Escape.
            if self.in_turn {
                self.interrupted = true;
            }
        }
        self.steered.insert(turn, Steered { uuid, text, dropped: false });
        self.write(message).await
    }

    /// Ask the agent to drop the queued message `uuid`; `pending` is what to do with its answer.
    async fn request_cancel(&mut self, pending: Pending, uuid: &str) -> Result<(), String> {
        self.request(
            pending,
            json!({"subtype": "cancel_async_message", "message_uuid": uuid}),
        )
        .await
    }

    /// The agent dropped the queued message `uuid` without taking it in (Claude Code's
    /// `command_lifecycle` reaching `cancelled`): a steered one goes back to the runner's queue,
    /// unless a withdrawal or send-now is asking for it: that one settles it on its own answer,
    /// which reads `cancelled: false` once the agent has dropped the message itself.
    fn steer_dropped(&mut self, uuid: &str) {
        let Some(turn) = self.steered.iter().find(|(_, held)| held.uuid == uuid).map(|(turn, _)| *turn) else {
            return;
        };
        let asked = self.pending.values().any(|p| matches!(p, Pending::Withdraw { turn: t } | Pending::SendNow { turn: t, .. } if *t == turn));
        if asked {
            if let Some(held) = self.steered.get_mut(&turn) {
                held.dropped = true;
            }
            return;
        }
        self.steered.remove(&turn);
        tracing::info!(pid = self.pid, turn, "steered message dropped by the agent");
        self.emit(DriverEvent::SteerRefused { turn });
    }

    async fn output(&mut self, line: &str) -> Result<(), String> {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            tracing::warn!(
                pid = self.pid,
                bytes = line.len(),
                "agent printed a line that is not JSON"
            );
            return Ok(());
        };
        // The id a `/clear` announces is not the one the transcript is written under; the
        // messages that follow carry the real one in `session_id`.
        if let (Some(from), Some(id)) = (&self.reset_from, message["session_id"].as_str()) {
            if id != from {
                tracing::info!(pid = self.pid, id, "agent is in the conversation its first message after a clear names");
                self.emit(DriverEvent::Conversation { id: id.into() });
                self.reset_from = None;
            }
        }
        // A subagent's own messages belong to its tool call, not to the conversation.
        if !message["parent_tool_use_id"].is_null() {
            return Ok(());
        }
        match message["type"].as_str() {
            Some("stream_event") => {
                self.begin_unprompted_turn();
                self.stream_event(&message["event"])
            }
            Some("assistant") => {
                self.begin_unprompted_turn();
                self.assistant(&message["message"])
            }
            Some("user") => {
                // A steered message echoes back when the agent takes it in.
                if message["isReplay"] == true {
                    let uuid = message["uuid"].as_str().unwrap_or_default();
                    if self.prompt.as_deref() == Some(uuid) {
                        self.prompt = None;
                        return Ok(());
                    }
                    let turn = self
                        .steered
                        .iter()
                        .find(|(_, held)| held.uuid == uuid)
                        .map(|(turn, _)| *turn);
                    if let Some(turn) = turn {
                        self.steered.remove(&turn);
                        if !self.in_turn {
                            // It started a turn of its own: the one running ended first.
                            self.in_turn = true;
                            self.interrupted = false;
                        }
                        self.emit(DriverEvent::Steered { turn });
                    }
                    return Ok(());
                }
                // A local command such as `/compact` answers as a user message wrapping its output.
                if let Some(text) = local_command_output(&message["message"]["content"]) {
                    self.emit(DriverEvent::Transcript(AgentEvent::Text { text }));
                }
                for event in tool_results(&message["message"]["content"], &self.calls) {
                    self.emit(DriverEvent::Transcript(event));
                }
                if self.background.results(&message["message"]["content"], self.pid) {
                    let tasks = self.background.list();
                    self.emit(DriverEvent::Tasks(tasks));
                }
            }
            Some("system") => self.system(&message),
            Some("result") => {
                self.result(&message);
                self.request(Pending::Settings { starting: false }, json!({"subtype": "get_settings"}))
                    .await?;
            }
            Some("command_lifecycle") if message["state"] == "cancelled" => {
                self.steer_dropped(message["command_uuid"].as_str().unwrap_or_default());
            }
            Some("conversation_reset") => {
                // `/clear` keeps the process and starts a new conversation. Its id comes from the
                // first message after this one, not from `new_conversation_id`.
                if let Some(from) = message["session_id"].as_str() {
                    tracing::info!(pid = self.pid, announced = ?message["new_conversation_id"].as_str(), trigger = ?message["trigger"].as_str(), "agent started a new conversation");
                    self.reset_from = Some(from.into());
                }
            }
            Some("control_request") => self.control_request(&message).await?,
            Some("control_response") => self.control_response(&message["response"]).await?,
            _ => {}
        }
        Ok(())
    }

    fn stream_event(&mut self, event: &Value) {
        match event["type"].as_str() {
            Some("message_start") => {
                if let Some(id) = event["message"]["id"].as_str() {
                    self.streamed.entry(id.to_string()).or_default();
                    self.streaming = Some(id.to_string());
                }
            }
            Some("content_block_delta") => {
                let delta = &event["delta"];
                let index = event["index"].as_u64().unwrap_or(0) as usize;
                match delta["type"].as_str() {
                    Some("text_delta") => {
                        if let Some(text) = delta["text"].as_str() {
                            self.streamed_of_current().push(index, text);
                            self.emit(DriverEvent::Transcript(AgentEvent::Text {
                                text: text.into(),
                            }));
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(text) = delta["thinking"].as_str() {
                            self.streamed_of_current().push(index, text);
                            self.emit(DriverEvent::Transcript(AgentEvent::Thought {
                                text: text.into(),
                            }));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn assistant(&mut self, message: &Value) {
        if let Some(used) = usage_tokens(&message["usage"]) {
            let model = message["model"].as_str().unwrap_or_default().to_string();
            if model != "<synthetic>" {
                self.last_usage = Some((model, used));
            }
        }
        let id = message["id"].as_str();
        for block in message["content"].as_array().into_iter().flatten() {
            if self.background.call(block) {
                let tasks = self.background.list();
                self.emit(DriverEvent::Tasks(tasks));
            }
            let kind = block["type"].as_str();
            if let Some(streamed) = id.and_then(|id| self.streamed.get_mut(id)) {
                if let Some(kind @ ("text" | "thinking")) = kind {
                    let thought = kind == "thinking";
                    let whole = block[if thought { "thinking" } else { "text" }]
                        .as_str()
                        .unwrap_or_default();
                    let event = match streamed.take_rest(whole) {
                        Rest::Nothing => None,
                        // The deltas that did arrive are the start of the block; what they
                        // missed is sent from the whole copy.
                        Rest::Missed(rest) => {
                            tracing::warn!(
                                pid = self.pid,
                                id,
                                missed = rest.len(),
                                "agent's stream events left out part of a block; sent from the whole message"
                            );
                            let text = rest.to_string();
                            Some(if thought {
                                AgentEvent::Thought { text }
                            } else {
                                AgentEvent::Text { text }
                            })
                        }
                        Rest::Revised { streamed } => {
                            tracing::info!(
                                pid = self.pid,
                                id,
                                streamed = streamed.len(),
                                whole = whole.len(),
                                "agent's whole block differs from its stream events; revised"
                            );
                            let text = whole.to_string();
                            Some(if thought {
                                AgentEvent::ThoughtRevised { streamed, text }
                            } else {
                                AgentEvent::TextRevised { streamed, text }
                            })
                        }
                    };
                    if let Some(event) = event {
                        self.emit(DriverEvent::Transcript(event));
                    }
                    continue;
                }
                streamed.skip();
            }
            if let Some(event) = assistant_block(block, &mut self.calls) {
                self.emit(DriverEvent::Transcript(event));
            }
        }
    }

    /// Claude Code starts a turn of its own when a subagent or a background task finishes; its
    /// first output with no prompt in flight says so, and the turn ends with a `result` like any
    /// other.
    fn begin_unprompted_turn(&mut self) {
        if self.in_turn {
            return;
        }
        self.in_turn = true;
        self.interrupted = false;
        tracing::info!(pid = self.pid, "agent began a turn no prompt started");
        self.emit(DriverEvent::TurnStart);
    }

    fn streamed_of_current(&mut self) -> &mut Streamed {
        let id = self.streaming.clone().unwrap_or_default();
        self.streamed.entry(id).or_default()
    }

    fn system(&mut self, message: &Value) {
        match message["subtype"].as_str() {
            Some("init") => {
                if let Some(model) = message["model"].as_str() {
                    self.resolved_model(model);
                }
                self.note_fast_state(message);
                if let Some(commands) = message["slash_commands"].as_array() {
                    let names = commands.iter().filter_map(|c| c.as_str().map(String::from));
                    self.emit(DriverEvent::Commands(names.collect()));
                }
            }
            // The level signal: the whole set of live background tasks, sent whenever it changes.
            // An ambient task (one that is always there, such as a monitor) is not work.
            Some("background_tasks_changed") => {
                self.background.set(message, self.pid);
                let tasks = self.background.list();
                self.emit(DriverEvent::Tasks(tasks));
            }
            Some("task_started" | "task_progress" | "task_notification") => {
                if let Some(end) = task_end(message) {
                    let id = message["task_id"].as_str().unwrap_or_default().to_string();
                    tracing::info!(pid = self.pid, task = %id, status = ?end.status, exit_code = ?end.exit_code, "background task ended");
                    self.emit(DriverEvent::TaskEnded { id, end });
                }
                if self.background.update(message, self.pid) {
                    let tasks = self.background.list();
                    self.emit(DriverEvent::Tasks(tasks));
                }
            }
            Some("status") => {
                if let Some(mode) = message["permissionMode"].as_str() {
                    if set_current(&mut self.options, "mode", mode) {
                        tracing::info!(pid = self.pid, mode, "agent changed its mode");
                        self.emit(DriverEvent::Mode(mode.into()));
                    }
                }
            }
            _ => {}
        }
    }

    fn ready(&mut self, settings: &Value) {
        let answer = &self.initialized;
        self.options = initial_options(answer, settings, self.model.as_deref(), self.env_model.as_deref());
        self.fast_state = answer["fast_mode_state"].as_str().unwrap_or("off").to_string();
        self.add_model_config(settings);
        let answer = &self.initialized;
        tracing::info!(pid = self.pid, models = self.models.len(), mode = %answer["current_permission_mode"], version = %answer["claude_code_version"], model = %settings["applied"]["model"], effort = %settings["applied"]["effort"], "agent ready");
        let commands: Option<Vec<String>> = answer["commands"]
            .as_array()
            .map(|c| c.iter().filter_map(|c| c["name"].as_str().map(String::from)).collect());
        self.emit(DriverEvent::Ready {
            options: self.options.clone(),
            conversation: None,
            history: None,
        });
        // After Ready, which drops events before it: the `init` message that also lists commands arrives only with the first prompt,
        // so a fresh pane's composer would have no skill picker until a message is sent.
        if let Some(commands) = commands {
            self.emit(DriverEvent::Commands(commands));
        }
    }

    /// Bring the model and effort controls up to what the agent reports it now runs, after a
    /// model change or a turn (where `/model` and `/effort` take effect).
    fn settings_changed(&mut self, settings: &Value) {
        let before = self.options.clone();
        if let Some(model) = settings["applied"]["model"].as_str() {
            self.resolved_model(model);
        }
        self.options.retain(|o| !["effort", "output_style", "fast_mode"].contains(&o.id.as_str()));
        self.add_model_config(settings);
        if self.options != before {
            self.emit(DriverEvent::Options(self.options.clone()));
        }
    }

    fn current_model(&self) -> Option<String> {
        self.options.iter().find(|o| o.id == "model").and_then(|o| match &o.kind {
            ConfigKind::Select { current, .. } => Some(current.clone()),
            _ => None,
        })
    }

    /// The controls after mode and model: effort, output style and fast mode.
    fn add_model_config(&mut self, settings: &Value) {
        let model = self.current_model();
        let effort = model.as_deref().and_then(|m| effort_option(&self.initialized, m, settings));
        let style = style_option(&self.initialized, settings);
        let fast = model.as_deref().filter(|m| has_fast_mode(&self.initialized, m)).map(|_| fast_option(&self.fast_state, self.fast_asked));
        self.options.extend(effort.into_iter().chain(style).chain(fast));
    }

    /// Keep the `fast_mode_state` of a message, when the model in use has fast mode.
    fn note_fast_state(&mut self, message: &Value) {
        let Some(state) = message["fast_mode_state"].as_str() else { return };
        if self.current_model().is_some_and(|m| has_fast_mode(&self.initialized, &m)) {
            if state != self.fast_state {
                tracing::info!(pid = self.pid, state, asked = self.fast_asked, "fast mode state");
            }
            self.fast_state = state.to_string();
        }
    }

    /// The model the conversation runs on, as `system/init` names it. The model control shows the
    /// choice that resolves to it, unless the one it shows already does.
    fn resolved_model(&mut self, model: &str) {
        let current = self
            .options
            .iter()
            .find(|o| o.id == "model")
            .and_then(|o| match &o.kind {
                ConfigKind::Select { current, .. } => Some(current.clone()),
                _ => None,
            });
        if current.as_deref().is_some_and(|c| resolves_to(&self.models, c, model)) {
            return;
        }
        let Some(value) = self
            .models
            .iter()
            .find(|(_, r)| r == model)
            .map(|(v, _)| v.clone())
        else {
            return;
        };
        if set_current(&mut self.options, "model", &value) {
            self.emit(DriverEvent::Options(self.options.clone()));
        }
    }

    /// Whether the agent runs `model`. Claude Code lists a model given with `--model` among its
    /// choices whatever it is, and resolves only a name it knows (an alias such as `sonnet`) to a
    /// different model id; a full id (`claude-…`) names itself, and is the agent's to refuse at the
    /// first turn. A `[1m]`-style suffix is the agent's context-window selector, not part of the name.
    fn knows_model(&self, model: &str) -> bool {
        let name = model.split('[').next().unwrap_or(model);
        model == "default"
            || name.starts_with("claude-")
            || self
                .models
                .iter()
                .any(|(value, resolved)| (value == model || value == name) && resolved != value)
    }

    fn result(&mut self, message: &Value) {
        self.note_fast_state(message);
        self.in_turn = false;
        self.streamed.clear();
        // Nothing asked during the turn can still be answered.
        self.permissions.clear();
        self.asks.clear();
        if let Some((model, used)) = self.last_usage.take() {
            let size = message["modelUsage"][&model]["contextWindow"].as_u64();
            if let Some(size) = size {
                self.emit(DriverEvent::Context(Some(ContextUse { used, size })));
            }
        }
        // A prompt interrupted before the agent echoed it was never written to the conversation,
        // whether it was still queued or already off the queue.
        let unread = self.prompt.take().is_some();
        let interrupted = std::mem::take(&mut self.interrupted);
        if interrupted && unread {
            tracing::info!(pid = self.pid, "interrupted before the agent took the prompt in");
            self.emit(DriverEvent::TurnDropped);
            return;
        }
        if interrupted {
            self.emit(DriverEvent::TurnEnd {
                stop_reason: "cancelled".into(),
            });
            return;
        }
        if message["is_error"] == true {
            let said = message["result"]
                .as_str()
                .filter(|r| !r.is_empty())
                .or_else(|| message["subtype"].as_str())
                .unwrap_or("the turn failed");
            self.emit(DriverEvent::TurnFailed {
                message: said.to_string(),
            });
            return;
        }
        let stop_reason = message["stop_reason"]
            .as_str()
            .unwrap_or("end_turn")
            .to_string();
        self.emit(DriverEvent::TurnEnd { stop_reason });
    }

    async fn control_request(&mut self, message: &Value) -> Result<(), String> {
        let id = message["request_id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let request = &message["request"];
        if request["subtype"] == "hook_callback" {
            let response = hook_answer(request, &self.voice);
            if response != json!({}) {
                tracing::info!(pid = self.pid, "voice line sent");
            }
            return self
                .write(json!({"type": "control_response", "response": {"subtype": "success", "request_id": id, "response": response}}))
                .await;
        }
        if request["subtype"] != "can_use_tool" {
            tracing::info!(pid = self.pid, subtype = %request["subtype"], "agent request refused: not one this host answers");
            return self
                .write(json!({"type": "control_response", "response": {"subtype": "error", "request_id": id, "error": "not supported by this host"}}))
                .await;
        }
        let tool = request["tool_name"].as_str().unwrap_or("tool");
        let input = request["input"].clone();
        let tool_call = request["tool_use_id"].as_str().map(String::from);
        if tool == "AskUserQuestion" && input["questions"].as_array().is_some_and(|q| !q.is_empty()) {
            let ask = Ask { control: id, input, answers: serde_json::Map::new(), at: 0, tool_call };
            return self.put_question(ask).await;
        }
        let (title, _) = tool_title(tool, &input);
        // Fields of a `can_use_tool` request, from Claude Code 2.1.314's own schema and the SDK's
        // `CanUseTool` options (https://code.claude.com/docs/en/agent-sdk/typescript): `description`,
        // `title`, `display_name`, `decision_reason`, `decision_reason_type`, `blocked_path`,
        // `suppress_always_allow_rule`, `default_to_no`, `agent_id`, `permission_suggestions`.
        let text = |value: &Value| value.as_str().filter(|t| !t.trim().is_empty()).map(String::from);
        let updates = always_updates(tool, &input, &request["permission_suggestions"]);
        let always = request["suppress_always_allow_rule"] != true
            && updates.as_array().is_some_and(|u| !u.is_empty());
        // An MCP tool's `description` is the server's or one of the arguments, not a reason.
        let is_mcp = tool.starts_with("mcp__");
        let label = text(&request["display_name"]);
        let mcp = self.mcp.describe(tool, &input, label.clone()).map(Box::new);
        let why = wheel_proto::PermWhy {
            reason: text(&request["description"]).or_else(|| text(&input["description"])).filter(|_| !is_mcp),
            decision_reason: text(&request["decision_reason"]),
            blocked_path: text(&request["blocked_path"]),
            always_rule: rule_names(&updates).filter(|_| always),
            trigger: text(&request["decision_reason_type"]),
            hook_event: text(&request["decision_reason_hook_event"]),
            hook_source: text(&request["decision_reason_hook_source"]),
            subagent: text(&request["agent_id"]),
            edit: perm_edit(tool, &input),
            mcp,
        };
        // The card goes out now with what is known; a server the last answer did not name is
        // asked about, and the answer is added to it.
        let ask_servers = is_mcp && !self.mcp.knows(tool);
        if let Some(call) = tool_call.as_ref().filter(|_| ask_servers) {
            self.mcp_waiting.insert(call.clone(), (tool.to_string(), input.clone(), label));
        }
        self.permissions.insert(id.clone(), (input.clone(), updates));
        self.emit(DriverEvent::Permission {
            request: id,
            title,
            tool_call,
            options: perm_options(always),
            why,
        });
        if ask_servers && !self.pending.values().any(|p| matches!(p, Pending::McpStatus)) {
            self.request(Pending::McpStatus, json!({"subtype": "mcp_status"})).await?;
        }
        Ok(())
    }

    /// Put question `ask.at` to the person, or refuse the tool call when the agent's input does not
    /// hold a question with options.
    async fn put_question(&mut self, ask: Ask) -> Result<(), String> {
        let id = format!("{}#{}", ask.control, ask.at);
        let Some(event) = question_request(&ask, &id) else {
            tracing::info!(pid = self.pid, "AskUserQuestion refused: question {} has no text or options", ask.at);
            return self.respond(&ask.control, json!({"behavior": "deny", "message": "The question had no text or options."})).await;
        };
        self.asks.insert(id, ask);
        self.emit(event);
        Ok(())
    }

    /// Take the person's choice for the waiting question: a pick records its label and asks the next
    /// question, or answers the tool call with every answer in `updatedInput.answers` after the
    /// last; anything else refuses the tool call.
    async fn answer_question(&mut self, mut ask: Ask, choice: Option<&str>) -> Result<(), String> {
        let question = &ask.input["questions"][ask.at];
        let label = driver::picked(choice)
            .and_then(|i| question["options"][i]["label"].as_str())
            .map(String::from);
        let Some(label) = label else {
            let message = match choice {
                Some(_) => "The person skipped the question.",
                None => "The request was withdrawn.",
            };
            return self.respond(&ask.control, json!({"behavior": "deny", "message": message})).await;
        };
        let text = question["question"].as_str().unwrap_or_default().to_string();
        ask.answers.insert(text, Value::String(label));
        ask.at += 1;
        if ask.at < ask.input["questions"].as_array().map_or(0, Vec::len) {
            return self.put_question(ask).await;
        }
        let mut input = ask.input;
        input["answers"] = Value::Object(ask.answers);
        self.respond(&ask.control, json!({"behavior": "allow", "updatedInput": input})).await
    }

    /// Answer the agent's `can_use_tool` request `id`.
    async fn respond(&mut self, id: &str, response: Value) -> Result<(), String> {
        self.write(json!({"type": "control_response", "response": {"subtype": "success", "request_id": id, "response": response}}))
            .await
    }

    async fn control_response(&mut self, response: &Value) -> Result<(), String> {
        let id = response["request_id"].as_str().unwrap_or_default();
        let Some(pending) = self.pending.remove(id) else {
            return Ok(());
        };
        let refused = (response["subtype"] != "success").then(|| {
            response["error"]
                .as_str()
                .unwrap_or("the agent refused")
                .to_string()
        });
        match pending {
            Pending::Withdraw { turn } => {
                let held = response["response"]["cancelled"] == true;
                tracing::info!(pid = self.pid, turn, held, "steered message withdrawn");
                if held || self.steered.get(&turn).is_some_and(|s| s.dropped) {
                    self.steered.remove(&turn);
                }
            }
            Pending::SendNow { turn, id } => {
                let held = response["response"]["cancelled"] == true;
                tracing::info!(pid = self.pid, turn, held, "steered message sent now");
                if held {
                    if let Some(Steered { text, .. }) = self.steered.remove(&turn) {
                        self.write_steered(turn, id, text, true).await?;
                    }
                } else if self.steered.get(&turn).is_some_and(|s| s.dropped) {
                    // Dropped by the agent before the cancel reached it: back to the queue.
                    self.steered.remove(&turn);
                    self.emit(DriverEvent::SteerRefused { turn });
                }
            }
            Pending::Initialize => {
                if let Some(e) = refused {
                    tracing::warn!(pid = self.pid, error = %e, "agent initialize refused");
                }
                let answer = &response["response"];
                self.models = offered_models(answer)
                    .into_iter()
                    .filter_map(|m| {
                        Some((
                            m["value"].as_str()?.to_string(),
                            m["resolvedModel"].as_str().unwrap_or_default().to_string(),
                        ))
                    })
                    .collect();
                if let Some(model) = &self.model {
                    if !self.knows_model(model) {
                        let offered: Vec<&str> = self
                            .models
                            .iter()
                            .filter(|(v, r)| v != r)
                            .map(|(v, _)| v.as_str())
                            .collect();
                        let error = format!(
                            "the agent does not know the model {model}; it offers {offered:?}, or a full model id starting claude-"
                        );
                        tracing::warn!(pid = self.pid, %model, %error, "agent started on an unknown model");
                        self.emit(DriverEvent::Refused(error));
                        return Ok(());
                    }
                }
                self.initialized = answer.clone();
                self.request(Pending::Settings { starting: true }, json!({"subtype": "get_settings"}))
                    .await?;
            }
            Pending::Settings { starting } => {
                if let Some(e) = &refused {
                    tracing::warn!(pid = self.pid, error = %e, "agent settings refused");
                }
                let settings = &response["response"];
                if starting {
                    self.ready(settings);
                    self.request(Pending::McpStatus, json!({"subtype": "mcp_status"})).await?;
                } else if refused.is_none() {
                    // A refusal carries no settings; reading it would drop the effort control.
                    self.settings_changed(settings);
                }
            }
            Pending::Interrupt => {}
            Pending::McpStatus => {
                // The answer holds server configs with their secrets: only `Servers` reads it,
                // and nothing logs it.
                if refused.is_none() {
                    self.mcp = crate::mcp::Servers::from_status(&response["response"]);
                }
                for (tool_call, (tool, input, label)) in std::mem::take(&mut self.mcp_waiting) {
                    if let Some(mcp) = self.mcp.describe(&tool, &input, label) {
                        self.emit(DriverEvent::McpFacts { tool_call, mcp });
                    }
                }
            }
            Pending::SetOption { id, value, reply } => {
                let ok = refused.is_none();
                let model_moved = id == "model" && ok;
                tracing::info!(pid = self.pid, option = %id, %value, ok, "agent option set");
                match refused {
                    Some(e) => {
                        let _ = reply.send(Err(e));
                    }
                    None => {
                        set_current(&mut self.options, &id, &value);
                        if id == "fast_mode" {
                            self.fast_asked = value == "on";
                            self.fast_state = value.clone();
                        }
                        self.emit(DriverEvent::OptionSet { options: self.options.clone(), reply });
                    }
                }
                if model_moved {
                    self.request(Pending::Settings { starting: false }, json!({"subtype": "get_settings"}))
                        .await?;
                }
            }
            Pending::StopTask { id, reply } => {
                tracing::info!(pid = self.pid, task = %id, refused = ?refused, "background task stop answered");
                let _ = reply.send(refused.map_or(Ok(()), Err));
            }
        }
        Ok(())
    }
}

/// The models `initialize` offers, without the "default" row when another is the same model:
/// "Default (recommended)" names none.
fn offered_models(answer: &Value) -> Vec<&Value> {
    let all: Vec<&Value> = answer["models"].as_array().into_iter().flatten().collect();
    let account = all.iter().find(|m| m["value"] == "default").and_then(|m| m["resolvedModel"].as_str()).filter(|r| !r.is_empty());
    let listed = account.is_some_and(|r| all.iter().any(|m| m["value"] != "default" && m["resolvedModel"] == r));
    all.into_iter().filter(|m| !(listed && m["value"] == "default")).collect()
}

/// A model name without its context-window suffix (`[1m]`).
fn base_model(model: &str) -> &str {
    model.split('[').next().unwrap_or(model)
}

/// Whether model choice `value` runs the model id `id`.
fn resolves_to(models: &[(String, String)], value: &str, id: &str) -> bool {
    let (value, id) = (base_model(value), base_model(id));
    value == id || models.iter().any(|(v, r)| (base_model(v) == value || base_model(r) == value) && base_model(r) == id)
}

/// The offered entry for model choice `model`: the one that names it, else one that differs from it
/// only by a context suffix.
fn model_entry<'a>(answer: &'a Value, model: &str) -> Option<&'a Value> {
    let offered = offered_models(answer);
    let names = |m: &Value, same: &dyn Fn(&str) -> bool| [&m["value"], &m["resolvedModel"]].into_iter().filter_map(Value::as_str).any(same);
    let exact = offered.iter().find(|m| names(m, &|n| n == model));
    exact.or_else(|| offered.iter().find(|m| names(m, &|n| base_model(n) == base_model(model)))).copied()
}

fn env_model(launch: &Launch) -> Option<String> {
    let set = launch.env.iter().find(|(k, _)| k == "ANTHROPIC_MODEL").map(|(_, v)| v.clone());
    set.or_else(|| std::env::var("ANTHROPIC_MODEL").ok()).filter(|m| !m.is_empty())
}

/// The `mode` and `model` controls: the choices as `initialize` describes them, what is
/// configured and running as `get_settings` reports it.
fn initial_options(answer: &Value, settings: &Value, requested: Option<&str>, env_model: Option<&str>) -> Vec<ConfigOption> {
    let mode = answer["current_permission_mode"]
        .as_str()
        .unwrap_or("default")
        .to_string();
    let mut modes: Vec<ConfigChoice> = MODES
        .iter()
        .map(|(value, name)| ConfigChoice {
            value: (*value).into(),
            name: (*name).into(),
            description: None,
            is_default: false,
        })
        .collect();
    if !modes.iter().any(|c| c.value == mode) {
        modes.push(ConfigChoice {
            value: mode.clone(),
            name: mode.clone(),
            description: None,
            is_default: false,
        });
    }
    let mut options = vec![ConfigOption {
        id: "mode".into(),
        name: "Mode".into(),
        description: None,
        category: Some("mode".into()),
        next_turn: false,
        kind: ConfigKind::Select {
            current: mode,
            choices: modes,
        },
    }];
    let offered = offered_models(answer);
    let account = answer["models"].as_array().into_iter().flatten().find(|m| m["value"] == "default").and_then(|m| m["resolvedModel"].as_str()).filter(|r| !r.is_empty());
    let resolved: Vec<(String, String)> = offered
        .iter()
        .filter_map(|m| Some((m["value"].as_str()?.to_string(), m["resolvedModel"].as_str().unwrap_or_default().to_string())))
        .collect();
    let mut models: Vec<ConfigChoice> = offered
        .iter()
        .filter_map(|m| {
            Some(ConfigChoice {
                value: m["value"].as_str()?.to_string(),
                name: m["displayName"].as_str().unwrap_or_default().to_string(),
                description: m["description"].as_str().map(String::from),
                is_default: false,
            })
        })
        .collect();
    let named = |model: &str| {
        resolved.iter().find(|(v, _)| v == model).or_else(|| resolved.iter().find(|(_, r)| r == model)).map(|(v, _)| v.clone())
    };
    let requested = requested.filter(|r| *r != "default");
    let applied = settings["applied"]["model"].as_str().filter(|a| !a.is_empty());
    // With nothing configured, a process started with no model runs its own default.
    let configured = env_model
        .or_else(|| settings["effective"]["env"]["ANTHROPIC_MODEL"].as_str())
        .or_else(|| settings["effective"]["model"].as_str())
        .filter(|m| !m.is_empty() && *m != "default");
    let default = match configured {
        Some(model) => Some(named(model).unwrap_or_else(|| model.to_string())),
        None => applied.filter(|_| requested.is_none()).or(account).and_then(named).or_else(|| models.first().map(|c| c.value.clone())),
    };
    // What the process runs: asked for at its start, else what it reports, else what is configured.
    let current = requested.map(String::from).or_else(|| match (applied, &default) {
        (Some(a), Some(d)) if resolves_to(&resolved, d, a) => default.clone(),
        (Some(a), _) => Some(named(a).unwrap_or_else(|| a.to_string())),
        (None, _) => default.clone(),
    });
    // A full id, or a choice with a context suffix (`opus[1m]`), is not among the offered ones.
    for extra in [&default, &current].into_iter().flatten() {
        if !models.iter().any(|c| c.value == *extra) {
            let name = extra
                .strip_suffix("[1m]")
                .and_then(named)
                .and_then(|v| models.iter().find(|c| c.value == v))
                .map_or_else(|| extra.clone(), |c| format!("{} (1M context)", c.name));
            models.insert(0, ConfigChoice { value: extra.clone(), name, description: None, is_default: false });
        }
    }
    for choice in &mut models {
        choice.is_default = Some(&choice.value) == default.as_ref();
    }
    if let Some(current) = current {
        options.push(ConfigOption {
            id: "model".into(),
            name: "Model".into(),
            description: None,
            category: Some("model".into()),
            next_turn: false,
            kind: ConfigKind::Select {
                current,
                choices: models,
            },
        });
    }
    options
}

/// The effort control for model choice `model`: the levels it takes and the one in force. None for
/// a model without effort levels.
fn effort_option(answer: &Value, model: &str, settings: &Value) -> Option<ConfigOption> {
    let current = settings["applied"]["effort"].as_str()?.to_string();
    let entry = model_entry(answer, model)?;
    let choices: Vec<ConfigChoice> = entry["supportedEffortLevels"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(|level| {
            let name = match level {
                "low" => "Low",
                "medium" => "Medium",
                "high" => "High",
                "xhigh" => "XHigh",
                "max" => "Max",
                other => other,
            };
            ConfigChoice { value: level.into(), name: name.into(), description: None, is_default: false }
        })
        .collect();
    Some(ConfigOption {
        id: "effort".into(),
        name: "Effort".into(),
        description: None,
        category: Some("thought_level".into()),
        next_turn: false,
        kind: ConfigKind::Select { current, choices },
    })
}

fn has_fast_mode(answer: &Value, model: &str) -> bool {
    model_entry(answer, model).is_some_and(|m| m["supportsFastMode"] == true)
}

/// The output style control, when the agent offers more than one style.
fn style_option(answer: &Value, settings: &Value) -> Option<ConfigOption> {
    let mut styles: Vec<&str> = answer["available_output_styles"].as_array()?.iter().filter_map(Value::as_str).collect();
    if styles.len() < 2 {
        return None;
    }
    let current = settings["effective"]["outputStyle"].as_str().or_else(|| answer["output_style"].as_str()).unwrap_or("default");
    if !styles.contains(&current) {
        styles.push(current);
    }
    let choices = styles
        .iter()
        .map(|s| ConfigChoice { value: (*s).into(), name: if *s == "default" { "Default".into() } else { (*s).into() }, description: None, is_default: false })
        .collect();
    Some(ConfigOption {
        id: "output_style".into(),
        name: "Style".into(),
        description: None,
        category: Some("model_config".into()),
        next_turn: false,
        kind: ConfigKind::Select { current: current.into(), choices },
    })
}

/// The fast mode control. With no choices it is read-only and says why.
fn fast_option(state: &str, asked: bool) -> ConfigOption {
    let toggle = |current: &str| {
        let choices = [("off", "Off"), ("on", "On")].map(|(v, n)| ConfigChoice { value: v.into(), name: n.into(), description: None, is_default: false });
        (current.to_string(), choices.to_vec())
    };
    let (current, choices) = match state {
        "cooldown" => ("Cooling down".to_string(), Vec::new()),
        "on" => toggle("on"),
        _ if asked => ("Claude turned it off".to_string(), Vec::new()),
        _ => toggle("off"),
    };
    ConfigOption {
        id: "fast_mode".into(),
        name: "Fast mode".into(),
        description: None,
        category: Some("model_config".into()),
        next_turn: false,
        kind: ConfigKind::Select { current, choices },
    }
}

/// The control request that sets option `id` to `value`, or why it cannot be set.
fn option_request(options: &[ConfigOption], id: &str, value: &str) -> Result<Value, String> {
    let Some(option) = options.iter().find(|o| o.id == id) else {
        return Err(format!("the agent has no option {id}"));
    };
    let ConfigKind::Select { choices, .. } = &option.kind else {
        return Err(format!("the agent cannot set {id}"));
    };
    if !choices.iter().any(|c| c.value == value) {
        let offered: Vec<&str> = choices.iter().map(|c| c.value.as_str()).collect();
        return Err(format!("{id} does not take {value}; it takes {offered:?}"));
    }
    Ok(match id {
        "mode" => json!({"subtype": "set_permission_mode", "mode": value}),
        "effort" => json!({"subtype": "apply_flag_settings", "settings": {"effortLevel": value}}),
        "output_style" => json!({"subtype": "apply_flag_settings", "settings": {"outputStyle": value}}),
        "fast_mode" => json!({"subtype": "apply_flag_settings", "settings": {"fastMode": value == "on"}}),
        _ => json!({"subtype": "set_model", "model": value}),
    })
}

/// Point select `id`'s current value at `value`; true when it moved.
fn set_current(options: &mut [ConfigOption], id: &str, value: &str) -> bool {
    let Some(ConfigKind::Select { current, .. }) =
        options.iter_mut().find(|o| o.id == id).map(|o| &mut o.kind)
    else {
        return false;
    };
    if current == value {
        return false;
    }
    *current = value.to_string();
    true
}

/// The tokens a request's usage block counts: its input, cache and output.
fn usage_tokens(usage: &Value) -> Option<u64> {
    if !usage.is_object() {
        return None;
    }
    let part = |key: &str| usage[key].as_u64().unwrap_or(0);
    Some(
        part("input_tokens")
            + part("cache_creation_input_tokens")
            + part("cache_read_input_tokens")
            + part("output_tokens"),
    )
}

fn input_str<'a>(input: &'a Value, key: &str) -> &'a str {
    input[key].as_str().unwrap_or_default()
}

/// A tool call's title and its kind, from the tool's name and input.
/// The file change an Edit or Write request asks for: Edit's `old_string` and `new_string`, Write's `content`.
fn perm_edit(tool: &str, input: &Value) -> Option<wheel_proto::PermEdit> {
    let path = input["file_path"].as_str()?.to_string();
    let part = |key: &str| input[key].as_str().unwrap_or_default().to_string();
    match tool {
        "Edit" => Some(wheel_proto::PermEdit { path, old: part("old_string"), new: part("new_string") }),
        "Write" => Some(wheel_proto::PermEdit { path, old: String::new(), new: part("content") }),
        _ => None,
    }
}

fn tool_title(tool: &str, input: &Value) -> (String, &'static str) {
    let path = || {
        let path = input_str(input, "file_path");
        if path.is_empty() {
            input_str(input, "notebook_path")
        } else {
            path
        }
    };
    let (title, kind) = match tool {
        "Bash" => (input_str(input, "command").to_string(), "execute"),
        "Read" => (format!("Read {}", path()), "read"),
        "Edit" | "MultiEdit" | "NotebookEdit" => (format!("Edit {}", path()), "edit"),
        "Write" => (format!("Write {}", path()), "edit"),
        "Grep" => {
            let pattern = input_str(input, "pattern");
            match input_str(input, "path") {
                "" => (format!("grep {pattern}"), "search"),
                at => (format!("grep {pattern} in {at}"), "search"),
            }
        }
        "Glob" => (format!("Find {}", input_str(input, "pattern")), "search"),
        "WebFetch" => (format!("Fetch {}", input_str(input, "url")), "fetch"),
        "WebSearch" => (format!("Search {}", input_str(input, "query")), "fetch"),
        "Task" | "Agent" => (input_str(input, "description").to_string(), "subagent"),
        "Skill" => (format!("Skill {}", input_str(input, "skill")), "skill"),
        "Workflow" => (format!("Workflow {}", workflow_meta(input).as_ref().and_then(|m| m["name"].as_str()).unwrap_or_default()), "other"),
        other if other.starts_with("mcp__") => (other.to_string(), "mcp"),
        other => (other.to_string(), "other"),
    };
    // A title the input left empty is the tool's name.
    let title = if title.trim().is_empty() || title.ends_with(' ') {
        tool.to_string()
    } else {
        title
    };
    (title, kind)
}

/// The `meta` of the workflow a `Workflow` call runs. Claude Code takes `scriptPath` over `script`,
/// and either over `name`.
fn workflow_meta(input: &Value) -> Option<Value> {
    let path = input_str(input, "scriptPath");
    if !path.is_empty() {
        // A relative path is the session's, not wheeld's.
        let path = std::path::Path::new(path);
        return script_meta(&std::fs::read_to_string(path.is_absolute().then_some(path)?).ok()?);
    }
    match input_str(input, "script") {
        "" => Some(input_str(input, "name")).filter(|n| !n.is_empty()).map(|name| serde_json::json!({"name": name})),
        script => script_meta(script),
    }
}

/// The object literal after `export const meta`, which Claude Code requires to be a plain one.
fn script_meta(script: &str) -> Option<Value> {
    let source = script.split_once("export const meta")?.1;
    let source = &source[source.find('{')?..];
    let (mut depth, mut at) = (0, 0);
    let mut json5 = String::new();
    while let Some(c) = source[at..].chars().next() {
        let rest = &source[at..];
        let len = if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            rest.find("*/")? + 2
        } else if matches!(c, '\'' | '"' | '`') {
            let mut escaped = false;
            let end = rest[1..].find(|q| {
                let closes = q == c && !escaped;
                escaped = q == '\\' && !escaped;
                closes
            })?;
            end + 2
        } else {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        json5.push(c);
                        return json5::from_str(&json5).ok();
                    }
                }
                _ => {}
            }
            c.len_utf8()
        };
        // JSON5 has no template literals; meta's can hold no interpolation.
        if c == '`' {
            json5.push_str(&Value::from(&rest[1..len - 1]).to_string());
        } else {
            json5.push_str(&rest[..len]);
        }
        at += len;
    }
    None
}

/// A workflow's phases, one numbered line each, with what the script says each does.
fn workflow_phases(meta: &Value) -> String {
    let phases = meta["phases"].as_array().into_iter().flatten();
    let lines = phases.filter_map(|p| Some((p["title"].as_str()?, p["detail"].as_str()))).enumerate();
    lines
        .map(|(i, (title, detail))| match detail {
            Some(detail) => format!("{}. {title}: {detail}", i + 1),
            None => format!("{}. {title}", i + 1),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A tool call's line: `tool_title`, except that a command the agent described is titled by the
/// description and carries the command as its detail.
fn tool_line(tool: &str, input: &Value) -> (String, &'static str, Option<String>) {
    let (title, kind) = tool_title(tool, input);
    let description = input_str(input, "description").trim();
    if tool == "Bash" && !description.is_empty() {
        return (description.to_string(), kind, Some(title));
    }
    (title, kind, None)
}

/// What a tool call shows of its input: an edit's diff, a write's new file.
fn tool_input_content(tool: &str, input: &Value) -> Vec<ToolContent> {
    let path = input_str(input, "file_path").to_string();
    let diff = |old: &Value, new: &Value| ToolContent::Diff {
        path: path.clone(),
        old_text: old.as_str().map(String::from),
        new_text: new.as_str().unwrap_or_default().to_string(),
    };
    match tool {
        "Edit" => vec![diff(&input["old_string"], &input["new_string"])],
        "MultiEdit" => input["edits"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| diff(&e["old_string"], &e["new_string"]))
            .collect(),
        "Write" => vec![diff(&Value::Null, &input["content"])],
        "Workflow" => workflow_meta(input)
            .map(|meta| workflow_phases(&meta))
            .filter(|text| !text.is_empty())
            .map(|text| ToolContent::Text { text })
            .into_iter()
            .collect(),
        _ => Vec::new(),
    }
}

/// What a conversation's tool calls need remembered until their results arrive.
#[derive(Default)]
struct Calls {
    /// TodoWrite calls, which show as a plan rather than a tool line, so their results show nothing.
    plans: HashSet<String>,
    /// Calls whose line shows their input — an edit's diff — which a successful result keeps.
    shown: HashSet<String>,
    /// Bash calls, whose results carry an exit status.
    commands: HashSet<String>,
}

/// One block of an assistant message as an event: text, a thought, a tool call, or a plan.
/// The output a local command printed, from the user message that carries it between
/// `<local-command-stdout>` tags; none for any other message, or an empty output.
fn local_command_output(content: &Value) -> Option<String> {
    let text = content.as_str()?.trim();
    let inner = text
        .strip_prefix("<local-command-stdout>")?
        .strip_suffix("</local-command-stdout>")?
        .trim();
    (!inner.is_empty()).then(|| inner.to_string())
}

fn assistant_block(block: &Value, calls: &mut Calls) -> Option<AgentEvent> {
    match block["type"].as_str()? {
        "text" => Some(AgentEvent::Text {
            text: block["text"].as_str()?.to_string(),
        }),
        "thinking" => Some(AgentEvent::Thought {
            text: block["thinking"].as_str()?.to_string(),
        }),
        "tool_use" => {
            let id = block["id"].as_str()?.to_string();
            let tool = block["name"].as_str().unwrap_or("tool");
            let input = &block["input"];
            if tool == "TodoWrite" {
                calls.plans.insert(id);
                let entries = input["todos"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|t| PlanItem {
                        content: input_str(t, "content").to_string(),
                        status: input_str(t, "status").to_string(),
                    })
                    .collect();
                return Some(AgentEvent::Plan { entries });
            }
            let (title, kind, detail) = tool_line(tool, input);
            let content = tool_input_content(tool, input);
            if !content.is_empty() {
                calls.shown.insert(id.clone());
            }
            if tool == "Bash" {
                calls.commands.insert(id.clone());
            }
            tracing::debug!(id, tool, items = content.len(), "tool call");
            Some(AgentEvent::ToolCall {
                id,
                title,
                tool_kind: kind.into(),
                status: "pending".into(),
                content,
                detail,
            })
        }
        _ => None,
    }
}

/// The tool results in a user message's content, each as the update that finishes its call. A
/// call that shows its input keeps it unless it failed; any other shows what the tool returned.
fn tool_results(content: &Value, calls: &Calls) -> Vec<AgentEvent> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"] == "tool_result")
        .filter_map(|b| {
            let id = b["tool_use_id"].as_str()?.to_string();
            if calls.plans.contains(&id) {
                return None;
            }
            let text = match &b["content"] {
                Value::String(text) => text.clone(),
                Value::Array(parts) => parts
                    .iter()
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            };
            let status = if b["is_error"] == true {
                "failed"
            } else {
                "completed"
            };
            let exit_code = calls
                .commands
                .contains(&id)
                .then(|| command_exit(status, &text))
                .flatten();
            tracing::debug!(id, status, bytes = text.len(), ?exit_code, "tool update");
            let keeps_input = calls.shown.contains(&id) && status == "completed";
            Some(AgentEvent::ToolUpdate {
                exit_code,
                content: (!text.is_empty() && !keeps_input)
                    .then(|| vec![ToolContent::Text { text }]),
                id,
                title: None,
                status: Some(status.into()),
            })
        })
        .collect()
}

/// A finished Bash call's exit status: 0 when it completed, else the `N` of the `Exit code N` line
/// Claude Code starts a failed command's result with (its only report of the status).
fn command_exit(status: &str, text: &str) -> Option<i32> {
    if status == "completed" {
        return Some(0);
    }
    text.lines().next()?.strip_prefix("Exit code ")?.trim().parse().ok()
}

/// The configuration directory whose `projects/` holds the conversations: the pane's own, else
/// the daemon's.
pub fn store(config_dir: Option<&Path>) -> Option<PathBuf> {
    config_dir
        .map(Path::to_path_buf)
        .or_else(|| Harness::Claude.daemon_home())
}

/// The directory as Claude Code names it in the store: the path the process sees, with every
/// symlink resolved.
fn store_cwd(cwd: &Path) -> String {
    std::fs::canonicalize(cwd)
        .unwrap_or_else(|_| cwd.to_path_buf())
        .display()
        .to_string()
}

/// Where the store keeps conversation `id`'s transcript. An id that is not one plain file name
/// (a client sent it) names no transcript, so it cannot reach outside the project's folder.
fn transcript(home: &Path, cwd: &Path, id: &str) -> std::io::Result<PathBuf> {
    if id.is_empty() || id.starts_with('.') || id.contains(['/', '\\']) {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("{id:?} is not a conversation id")));
    }
    Ok(claude_project_dir(home, &store_cwd(cwd)).join(format!("{id}.jsonl")))
}

/// A fresh conversation id: a random version 4 UUID, as Claude Code's own are.
pub fn new_conversation_id() -> String {
    use std::io::Read;
    let mut raw = [0u8; 16];
    let read = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut raw));
    if read.is_err() {
        // Unique enough for a conversation id when the random device is unreadable.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        raw = (nanos ^ (u128::from(std::process::id()) << 64)).to_be_bytes();
    }
    raw[6] = (raw[6] & 0x0f) | 0x40;
    raw[8] = (raw[8] & 0x3f) | 0x80;
    let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// A conversation's history read from its transcript: agent output before its first prompt, and
/// each prompt with the agent's output after it.
#[derive(Default, Debug)]
pub struct History {
    pub before: Vec<AgentEvent>,
    pub turns: Vec<(String, Vec<AgentEvent>)>,
    /// How each message of the person's is known again, in order.
    pub said: Vec<Said>,
}

/// What a harness stored of a message of the person's besides its text.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    /// The id it was handed over under.
    Id(String),
    /// When it was stored, in Unix milliseconds: a harness that takes no id.
    At(u64),
}

/// Whether a user entry is Claude Code's note that a background task ended, not something the
/// person wrote: the entry says so in `origin.kind`, and its text opens with a
/// `<task-notification>` block. A message that only mentions the tag later in its text is the
/// person's.
fn is_task_notification(entry: &Value) -> bool {
    let text = match &entry["message"]["content"] {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    };
    entry["origin"]["kind"] == "task-notification" || text.trim_start().starts_with("<task-notification>")
}

/// The prompt a user entry carries, if it is one the person wrote.
fn prompt_text(entry: &Value) -> Option<String> {
    if entry["isMeta"] == true || between_turns(&entry["message"]) || is_task_notification(entry) {
        return None;
    }
    let text = match &entry["message"]["content"] {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => {
            if blocks.iter().any(|b| b["type"] == "tool_result") {
                return None;
            }
            blocks
                .iter()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        }
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

/// The text of a message the person wrote that this entry holds, and the id it was sent under: a
/// prompt, or one the running turn took in, which Claude Code stores as a `queued_command`
/// attachment.
fn person_prompt(entry: &Value) -> Option<(String, Option<&str>)> {
    match entry["type"].as_str() {
        Some("user") => Some((prompt_text(entry)?, entry["uuid"].as_str())),
        Some("attachment") => {
            let queued = &entry["attachment"];
            let theirs = queued["type"] == "queued_command"
                && queued["commandMode"] == "prompt"
                && queued["isMeta"] != true
                && matches!(queued["origin"]["kind"].as_str(), None | Some("human"));
            if !theirs {
                return None;
            }
            let text = match &queued["prompt"] {
                Value::String(text) => text.clone(),
                Value::Array(blocks) => blocks.iter().filter_map(|b| b["text"].as_str()).collect(),
                _ => return None,
            };
            (!text.is_empty()).then(|| (text, queued["source_uuid"].as_str()))
        }
        _ => None,
    }
}

/// The message a fork of conversation `id` through its first `turns` turns stops at: the uuid of
/// the last message before turn `turns + 1` starts. A turn is counted as `history` counts it, by
/// the prompts the person wrote. None when the fork holds the whole conversation, because there is
/// no turn after the `turns`th. An error when the conversation has fewer turns, or none.
pub fn fork_point(home: &Path, cwd: &Path, id: &str, turns: usize) -> Result<Option<String>, String> {
    if turns == 0 {
        return Err("a fork holds at least one turn".into());
    }
    let text = transcript(home, cwd, id)
        .and_then(std::fs::read_to_string)
        .map_err(|e| format!("the agent keeps no conversation {id} for {}: {e}", cwd.display()))?;
    let (mut seen, mut last) = (0usize, None::<String>);
    for line in text.lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if entry["isSidechain"] == true {
            continue;
        }
        let kind = entry["type"].as_str();
        if person_prompt(&entry).is_some() {
            seen += 1;
            if seen > turns {
                return Ok(last);
            }
        }
        if matches!(kind, Some("user" | "assistant")) {
            if let Some(uuid) = entry["uuid"].as_str() {
                last = Some(uuid.to_string());
            }
        }
    }
    if seen < turns {
        return Err(format!("conversation {id} has {seen} turn(s); a fork needs {turns}"));
    }
    Ok(None)
}

/// True when the store holds no transcript for conversation `id`: the file is not there. A file
/// that is there but cannot be read is not missing — that may pass.
pub fn missing(home: &Path, cwd: &Path, id: &str) -> bool {
    matches!(
        transcript(home, cwd, id).and_then(std::fs::metadata),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    )
}

/// Read conversation `id`'s history, or None when the store does not hold it.
pub fn history(home: &Path, cwd: &Path, id: &str) -> Option<History> {
    let text = transcript(home, cwd, id).and_then(std::fs::read_to_string).ok()?;
    let mut history = History::default();
    let mut calls = Calls::default();
    for line in text.lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if entry["isSidechain"] == true {
            continue;
        }
        if let Some((prompt, id)) = person_prompt(&entry) {
            history.said.extend(id.map(|id| Said::Id(id.into())));
            history.turns.push((prompt, Vec::new()));
            continue;
        }
        let events = match entry["type"].as_str() {
            Some("user") if !is_task_notification(&entry) => tool_results(&entry["message"]["content"], &calls),
            Some("assistant") => entry["message"]["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|b| assistant_block(b, &mut calls))
                .collect(),
            _ => continue,
        };
        match history.turns.last_mut() {
            Some((_, output)) => output.extend(events),
            None => history.before.extend(events),
        }
    }
    Some(history)
}

/// How much of a transcript's start is read for its title.
const TITLE_HEAD: usize = 256 * 1024;
/// How much of a transcript's end is read for its last reply and its newest generated title.
const REPLY_TAIL: usize = 128 * 1024;
/// The longest last reply a listing carries, in characters, before the cut.
const REPLY_CHARS: usize = 300;

/// The bytes of `path` from `from` to the end, or the first `len` bytes when `from` is 0 and the
/// file is longer.
fn read_span(path: &Path, from: u64, len: u64) -> Vec<u8> {
    use std::io::{Read, Seek, SeekFrom};
    let mut bytes = Vec::new();
    if let Ok(mut file) = std::fs::File::open(path) {
        if file.seek(SeekFrom::Start(from)).is_ok() {
            let _ = file.take(len).read_to_end(&mut bytes);
        }
    }
    bytes
}

/// The start of an agent's reply for a card: its first paragraph with the whitespace collapsed.
/// A paragraph longer than `REPLY_CHARS` is cut at the last sentence end after its first hundred
/// characters, else at the last space, and any Markdown marker the cut left open (a backtick, a
/// `**`, a link) is dropped with the text after it, so a client that renders the Markdown never
/// meets half of one.
fn reply_excerpt(text: &str) -> String {
    let first = text.split("\n\n").map(str::trim).find(|p| !p.is_empty()).unwrap_or("");
    let collapsed = first.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= REPLY_CHARS {
        return collapsed;
    }
    let cut: String = collapsed.chars().take(REPLY_CHARS).collect();
    let sentence = cut
        .char_indices()
        .filter(|&(i, c)| i >= 100 && matches!(c, '.' | '!' | '?') && (i + 1 == cut.len() || cut[i + 1..].starts_with(' ')))
        .map(|(i, _)| i + 1)
        .next_back();
    let end = sentence.or_else(|| cut.rfind(' ')).unwrap_or(cut.len());
    let mut out = cut[..end].trim_end().to_string();
    loop {
        let before = out.len();
        if out.matches('`').count() % 2 == 1 {
            out.truncate(out.rfind('`').unwrap_or(0));
        }
        if out.matches("**").count() % 2 == 1 {
            out.truncate(out.rfind("**").unwrap_or(0));
        }
        if let Some(open) = out.rfind('[') {
            if !(out[open..].contains("](") && out[open..].contains(')')) {
                out.truncate(open);
            }
        }
        out.truncate(out.trim_end().len());
        if out.len() == before {
            break;
        }
    }
    format!("{out}…")
}

/// The text of an assistant entry that is the main thread's own words: its text blocks joined and
/// cut by `reply_excerpt`. None for a tool call, a side thread or no text.
fn reply_text(entry: &Value) -> Option<String> {
    if entry["type"] != "assistant" || entry["isSidechain"] == true {
        return None;
    }
    let text = entry["message"]["content"]
        .as_array()?
        .iter()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let excerpt = reply_excerpt(&text);
    (!excerpt.is_empty()).then_some(excerpt)
}

/// One transcript's title, last reply and time. The title is the `ai-title` Claude Code wrote
/// into it, the newest one when it wrote several, and the first prompt when it wrote none. A
/// transcript longer than `TITLE_HEAD` is read from both ends; a shorter one is read once.
fn conversation_info(path: &Path, id: &str, shown: &str, updated_at: String) -> ConversationInfo {
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let head = read_span(path, 0, TITLE_HEAD as u64);
    let tail = if size > TITLE_HEAD as u64 {
        read_span(path, size.saturating_sub(REPLY_TAIL as u64), REPLY_TAIL as u64)
    } else {
        Vec::new()
    };
    let entries = |bytes: &[u8]| -> Vec<Value> {
        String::from_utf8_lossy(bytes)
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect()
    };
    let long = size > TITLE_HEAD as u64;
    let (head, tail) = (entries(&head), entries(&tail));
    // The end of the file when it was read separately, even when that end holds no entry that
    // parses; the start only when it is the whole file.
    let newest = if long { &tail } else { &head };
    let ai_title = head
        .iter()
        .chain(tail.iter())
        .rev()
        .find_map(|e| (e["type"] == "ai-title").then(|| e["aiTitle"].as_str()).flatten())
        .map(str::to_string);
    let title = ai_title.or_else(|| {
        head.iter()
            .filter(|e| e["type"] == "user" && e["isSidechain"] != true)
            .find_map(prompt_text)
    });
    let last_reply = newest.iter().rev().find_map(reply_text);
    ConversationInfo {
        id: id.to_string(),
        cwd: shown.to_string(),
        title,
        updated_at: Some(updated_at),
        current: false,
        last_reply,
    }
}

/// One page of the conversations the store holds for `cwd`, newest first: at most `limit` of
/// those last worked in before `before` (an `updated_at` as `iso8601` writes it), and whether
/// older ones remain. Only the page's files are opened; the rest are timed from their directory
/// entries. The store belongs to the directory, so this lists whatever else ran Claude Code there
/// too (ADR-0006).
pub fn conversations(home: &Path, cwd: &Path, limit: Option<usize>, before: Option<(&str, Option<&str>)>) -> (Vec<ConversationInfo>, bool) {
    let dir = claude_project_dir(home, &store_cwd(cwd));
    let shown = cwd.display().to_string();
    let mut found: Vec<(String, String, std::path::PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else {
            continue;
        };
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        found.push((iso8601(modified), id, path));
    }
    // Every file is timed from its directory entry; only the page's are opened.
    let items = found
        .into_iter()
        .map(|(updated_at, id, path)| (updated_at.clone(), id.clone(), (updated_at, id, path)))
        .collect();
    let (page, more) = crate::resume::select_page(items, limit, before);
    let page = page
        .into_iter()
        .map(|(updated_at, id, path)| conversation_info(&path, &id, &shown, updated_at))
        .collect();
    (page, more)
}

/// A time as an ISO 8601 UTC timestamp with microseconds, which sorts as text. Civil date from
/// days after Howard Hinnant's `civil_from_days`.
pub(crate) fn iso8601(at: std::time::SystemTime) -> String {
    let at = at.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let (seconds, micros) = (at.as_secs(), at.subsec_micros());
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    let (hour, minute, second) = (rest / 3600, (rest % 3600) / 60, rest % 60);
    // March-based years, so a leap day lands at the end of its own year.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = era * 400 + yoe + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{micros:06}Z")
}

#[cfg(test)]
mod tests {
    use super::{is_task_notification, output_file_named, prompt_text, reply_excerpt, task_end, words, Background, Rest, Streamed};
    use serde_json::json;

    #[test]
    fn a_bash_result_carries_its_exit_code() {
        use super::{assistant_block, tool_results, Calls};
        use wheel_proto::AgentEvent;
        let mut calls = Calls::default();
        let call = |id: &str, name: &str, input: serde_json::Value| json!({"type": "tool_use", "id": id, "name": name, "input": input});
        assistant_block(&call("a", "Bash", json!({"command": "ls"})), &mut calls);
        assistant_block(&call("b", "Bash", json!({"command": "false"})), &mut calls);
        assistant_block(&call("c", "Read", json!({"file_path": "/x"})), &mut calls);
        let results = tool_results(&json!([
            {"type": "tool_result", "tool_use_id": "a", "content": "a\nb"},
            {"type": "tool_result", "tool_use_id": "b", "is_error": true, "content": "Exit code 2\nnope"},
            {"type": "tool_result", "tool_use_id": "c", "content": "text"},
        ]), &calls);
        let codes: Vec<Option<i32>> = results.iter().map(|e| match e { AgentEvent::ToolUpdate { exit_code, .. } => *exit_code, _ => panic!() }).collect();
        assert_eq!(codes, [Some(0), Some(2), None]);
        assert_eq!(super::command_exit("failed", "Permission denied"), None);
    }

    #[test]
    fn a_task_message_before_the_set_lists_its_task_is_applied_when_it_does() {
        let mut bg = Background::default();
        let started = json!({"subtype": "task_started", "task_id": "b1", "tool_use_id": "toolu_1"});
        assert!(!bg.update(&started, 1));
        bg.call(&json!({"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {"command": "sleep 9", "run_in_background": true}}));
        bg.set(&json!({"tasks": [{"task_id": "b1", "task_type": "local_bash", "description": "Sleep"}]}), 1);
        let tasks = bg.list();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].call.as_deref(), Some("toolu_1"));
        assert_eq!(tasks[0].command.as_deref(), Some("sleep 9"));
        bg.set(&json!({"tasks": []}), 1);
        assert!(bg.list().is_empty());
    }

    #[test]
    fn a_workflow_lists_every_declared_phase_before_it_has_an_agent() {
        let mut bg = super::Background::default();
        let script = "export const meta = {name: 'w', phases: [{title: 'Assess'}, {title: 'Land'}]}";
        bg.call(&json!({"type": "tool_use", "id": "c1", "name": "Workflow", "input": {"script": script}}));
        bg.set(&json!({"tasks": [{"task_id": "w1", "task_type": "local_workflow", "description": "w"}]}), 1);
        bg.update(&json!({"subtype": "task_progress", "task_id": "w1", "tool_use_id": "c1", "workflow_progress": [{"type": "workflow_phase", "index": 1, "title": "Extra"}]}), 1);
        assert_eq!(bg.list()[0].phases, ["Assess", "Land", "Extra"]);
    }

    #[test]
    fn a_workflow_call_is_titled_with_the_workflow_it_runs() {
        let title = |input: serde_json::Value| super::tool_title("Workflow", &input).0;
        let script = "export const meta = {\n  // name: 'comment'\n  description: 'says name: \\'quoted\\'',\n  phases: [{ name: 'nested' }],\n  name: 'wrap-up',\n}\nreturn 1";
        assert_eq!(title(json!({"script": script})), "Workflow wrap-up");
        let meta = super::workflow_meta(&json!({"script": "export const meta = {name: 'w', phases: [{title: 'Assess', detail: 'what changed'}, {title: 'Land'}]}"})).unwrap();
        assert_eq!(super::workflow_phases(&meta), "1. Assess: what changed\n2. Land");
        assert_eq!(title(json!({"script": "export const meta = {name: `ticked`, description: `two\nlines`}"})), "Workflow ticked");
        assert_eq!(title(json!({"name": "saved"})), "Workflow saved");
        assert_eq!(title(json!({"name": "saved", "script": script})), "Workflow wrap-up");

        let file = std::env::temp_dir().join(format!("wheel-workflow-{}.js", std::process::id()));
        std::fs::write(&file, "export const meta = { name: 'from-file' }").unwrap();
        assert_eq!(title(json!({"scriptPath": file, "script": script, "name": "saved"})), "Workflow from-file");
        std::fs::remove_file(&file).unwrap();

        assert_eq!(title(json!({"scriptPath": "relative.js", "name": "saved"})), "Workflow");
        assert_eq!(title(json!({"script": "export const meta = { description: 'x' }\nconst a = { name: 'no' }"})), "Workflow");
        assert_eq!(title(json!({})), "Workflow");
    }

    #[test]
    fn a_workflow_is_progress_work_with_its_agents_and_summary() {
        use wheel_proto::{StepState, TaskKind};
        let mut bg = Background::default();
        bg.set(&json!({"tasks": [{"task_id": "w1", "task_type": "local_workflow", "description": "wrap-up"}, {"task_id": "b1", "description": "Sleep"}]}), 1);
        let progress = json!({"subtype": "task_progress", "task_id": "w1", "summary": "Reviewing", "usage": {"total_tokens": 350700, "tool_uses": 40, "duration_ms": 1000},
            "workflow_progress": [
                {"type": "workflow_phase", "index": 0, "title": "Review"},
                {"type": "workflow_agent", "index": 0, "label": "bugs", "state": "done", "phaseIndex": 0, "tokens": 9000},
                {"type": "workflow_agent", "index": 1, "label": "perf", "state": "progress", "phaseTitle": "Verify", "startedAt": 5},
                {"type": "workflow_agent", "index": 2, "label": "docs", "state": "error", "phaseIndex": 0},
                {"type": "workflow_agent", "index": 3, "label": "land", "state": "start", "queuedAt": 7},
            ]});
        assert!(bg.update(&progress, 1));
        let tasks = bg.list();
        assert_eq!((tasks[0].kind, tasks[1].kind), (TaskKind::Agent, TaskKind::Shell));
        assert_eq!((tasks[0].summary.as_deref(), tasks[0].tokens), (Some("Reviewing"), Some(350700)));
        let steps: Vec<(&str, Option<&str>, StepState)> = tasks[0].steps.iter().map(|s| (s.label.as_str(), s.phase.as_deref(), s.state)).collect();
        assert_eq!(steps, [("bugs", Some("Review"), StepState::Done), ("perf", Some("Verify"), StepState::Running), ("docs", Some("Review"), StepState::Failed), ("land", None, StepState::Queued)]);
        // A later message without the list keeps it.
        bg.update(&json!({"subtype": "task_progress", "task_id": "w1", "usage": {"total_tokens": 360000, "tool_uses": 41, "duration_ms": 2000}}), 1);
        assert_eq!(bg.list()[0].steps.len(), 4);
    }

    #[test]
    fn the_output_file_is_read_to_the_end_of_its_sentence() {
        let said = "Command running in background with ID: b8. Output is being written to: /private/tmp/My Files/b8.output. You will be notified when it completes.";
        assert_eq!(output_file_named(said).as_deref(), Some("/private/tmp/My Files/b8.output"));
        assert_eq!(output_file_named("Output is being written to: /t/x.output.").as_deref(), Some("/t/x.output"));
        assert_eq!(output_file_named("Output is being written to: /t/x.output\nmore").as_deref(), Some("/t/x.output"));
        assert_eq!(output_file_named("no file here"), None);
    }

    fn user(content: &str) -> serde_json::Value {
        json!({"type": "user", "message": {"role": "user", "content": content}})
    }

    fn notification(status: &str, summary: &str) -> String {
        format!("<task-notification>\n<task-id>b1</task-id>\n<status>{status}</status>\n<summary>{summary}</summary>\n</task-notification>")
    }

    #[test]
    fn a_reply_card_takes_the_first_paragraph_and_never_a_half_open_marker() {
        // The first paragraph only, whitespace collapsed, short enough to keep whole.
        assert_eq!(reply_excerpt("Done.\n  It hangs\non the rename.\n\n- one\n- two"), "Done. It hangs on the rename.");
        // Longer than the cut: ends at a sentence, not mid-word.
        let sentence = "The reconnect loop never stops because the timer is not cleared after a drop. ";
        let long = sentence.repeat(6);
        let cut = reply_excerpt(&long);
        assert!(cut.ends_with(".…"), "{cut}");
        assert!(cut.chars().count() <= 302, "{cut}");
        // A bold marker the cut would leave open goes, with what follows it.
        let bold = format!("{} **Bead `wheel-t42o`:** it lists what to check in the running app and then some more words follow here", "x".repeat(280));
        let cut = reply_excerpt(&bold);
        assert!(!cut.contains("**") && !cut.contains('`'), "{cut}");
        // An open link and an open code span go too.
        let link = format!("{} see [the docs](https://example.com/a/very/long/path/that/keeps/going/and/going", "y ".repeat(140));
        let cut = reply_excerpt(&link);
        assert!(!cut.contains('[') && !cut.contains("]("), "{cut}");
        let code = format!("{} run `cargo test -p wheeld --lib resume and then more words that run on forever", "z ".repeat(140));
        assert!(!reply_excerpt(&code).contains('`'));
    }

    #[test]
    fn a_task_notification_says_how_its_task_ended() {
        use wheel_proto::TaskStatus;
        let end = |status: &str, summary: &str| {
            task_end(&json!({"subtype": "task_notification", "task_id": "t", "status": status, "summary": summary}))
                .map(|e| (e.status, e.exit_code))
        };
        assert_eq!(end("failed", "Background command \"build\" failed (exit code 2)"), Some((TaskStatus::Failed, Some(2))));
        assert_eq!(end("completed", "Background command \"x\" completed (exit code 0)"), Some((TaskStatus::Completed, Some(0))));
        assert_eq!(end("completed", "Agent \"find\" finished"), Some((TaskStatus::Completed, None)));
        assert_eq!(end("killed", "stopped"), Some((TaskStatus::Stopped, None)));
        assert_eq!(end("running", ""), None);
        assert_eq!(task_end(&json!({"subtype": "task_progress", "status": "completed"})), None);
    }

    #[test]
    fn a_task_notification_is_not_a_prompt() {
        let entry = user(&notification("completed", "Background command \"wait\" completed (exit code 0)"));
        assert_eq!(prompt_text(&entry), None);
        assert!(is_task_notification(&entry));
        let killed = user(&notification("killed", "Background command \"wait\" was stopped"));
        assert_eq!(prompt_text(&killed), None);
        assert!(is_task_notification(&killed));
    }

    #[test]
    fn an_entry_marked_as_a_task_notification_is_one_whatever_its_text() {
        let mut entry = user("something else");
        entry["origin"] = json!({"kind": "task-notification"});
        assert_eq!(prompt_text(&entry), None);
        assert!(is_task_notification(&entry));
    }

    #[test]
    fn a_message_that_mentions_the_tag_mid_text_is_still_the_persons() {
        let text = "why does <task-notification> show up as my message?";
        let entry = user(text);
        assert!(!is_task_notification(&entry));
        assert_eq!(prompt_text(&entry).as_deref(), Some(text));
    }

    #[test]
    fn history_holds_every_message_of_the_persons_under_the_id_it_was_sent_with() {
        use super::{claude_project_dir, fork_point, history, store_cwd, Said};
        use serde_json::json;
        use std::path::Path;
        let dir = crate::test_support::scratch();
        let cwd = Path::new("/nowhere");
        let home = dir.join("home");
        let store = claude_project_dir(&home, &store_cwd(cwd));
        std::fs::create_dir_all(&store).unwrap();
        // A command run with no arguments, then a message the turn took in, then one Claude
        // Code queued for itself.
        let command = "<command-message>orchestrate</command-message>\n<command-name>/orchestrate</command-name>";
        let lines = [
            json!({"type": "user", "uuid": "u1", "message": {"role": "user", "content": command}}),
            json!({"type": "assistant", "uuid": "a1", "message": {"content": [{"type": "text", "text": "ok"}]}}),
            json!({"type": "attachment", "uuid": "x1", "attachment": {"type": "queued_command", "commandMode": "prompt", "prompt": "also B", "source_uuid": "u2"}}),
            json!({"type": "attachment", "uuid": "x2", "attachment": {"type": "queued_command", "commandMode": "prompt", "prompt": "a report", "source_uuid": "u3", "isMeta": true, "origin": {"kind": "peer"}}}),
        ];
        std::fs::write(store.join("c1.jsonl"), lines.map(|l| format!("{l}\n")).concat()).unwrap();
        let found = history(&home, cwd, "c1").unwrap();
        assert_eq!(found.said, [Said::Id("u1".into()), Said::Id("u2".into())]);
        assert_eq!(found.turns.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), [command, "also B"]);
        assert_eq!(fork_point(&home, cwd, "c1", 1), Ok(Some("a1".into())));
        assert_eq!(fork_point(&home, cwd, "c1", 2), Ok(None));
    }

    #[test]
    fn history_leaves_a_task_notification_out_of_its_turn() {
        use super::history;
        let home = crate::test_support::scratch();
        let cwd = std::path::Path::new("/work/proj");
        let dir = crate::resume::claude_project_dir(&home, &super::store_cwd(cwd));
        std::fs::create_dir_all(&dir).unwrap();
        let lines = [
            user("start the build"),
            user(&notification("completed", "Background command \"build\" completed (exit code 0)")),
        ];
        let body: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        std::fs::write(dir.join("c1.jsonl"), body.join("\n")).unwrap();
        let found = history(&home, cwd, "c1").unwrap();
        assert_eq!(found.turns.len(), 1);
        assert_eq!(found.turns[0].0, "start the build");
        assert!(found.turns[0].1.is_empty());
    }

    #[test]
    fn a_fork_point_is_the_last_message_before_the_next_prompt() {
        use super::fork_point;
        let home = crate::test_support::scratch();
        let cwd = std::path::Path::new("/work/proj");
        let dir = crate::resume::claude_project_dir(&home, &super::store_cwd(cwd));
        std::fs::create_dir_all(&dir).unwrap();
        let line = |kind: &str, uuid: &str, text: &str| match kind {
            "user" => serde_json::json!({"type": "user", "uuid": uuid, "message": {"role": "user", "content": text}}),
            _ => serde_json::json!({"type": "assistant", "uuid": uuid, "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}}),
        };
        let lines = [
            line("user", "u1", "one"),
            line("assistant", "a1", "reply one"),
            line("assistant", "a1b", "more of reply one"),
            line("user", "u2", "two"),
            line("assistant", "a2", "reply two"),
        ];
        let body: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        std::fs::write(dir.join("c1.jsonl"), body.join("\n")).unwrap();
        let first = fork_point(&home, cwd, "c1", 1);
        let all = fork_point(&home, cwd, "c1", 2);
        let past = fork_point(&home, cwd, "c1", 3);
        let none = fork_point(&home, cwd, "c1", 0);
        assert_eq!(first, Ok(Some("a1b".to_string())));
        assert_eq!(all, Ok(None));
        assert!(past.unwrap_err().contains("has 2 turn(s)"));
        assert!(none.is_err());
    }

    #[test]
    fn the_model_control_marks_the_configured_model_in_place_of_a_default_row() {
        let levels = ["low", "medium", "high"];
        let answer = json!({"models": [
            {"value": "default", "resolvedModel": "claude-opus-5-5", "displayName": "Default (recommended)"},
            {"value": "opus", "resolvedModel": "claude-opus-5-5", "displayName": "Opus 5.5", "supportedEffortLevels": levels},
            {"value": "sonnet", "resolvedModel": "claude-sonnet-5-5", "displayName": "Sonnet 5.5", "supportedEffortLevels": levels},
            {"value": "haiku", "resolvedModel": "claude-haiku-5-5", "displayName": "Haiku 5.5"},
        ]});
        let read = |settings: serde_json::Value, requested: Option<&str>| {
            let options = super::initial_options(&answer, &settings, requested, None);
            let select = |id: &str| options.iter().find(|o| o.id == id).map(|o| match &o.kind {
                wheel_proto::ConfigKind::Select { current, choices } => (current.clone(), choices.clone()),
                _ => panic!(),
            });
            let (current, choices) = select("model").unwrap();
            let values: Vec<String> = choices.iter().map(|c| c.value.clone()).collect();
            let default: Vec<String> = choices.iter().filter(|c| c.is_default).map(|c| c.value.clone()).collect();
            assert!(select("effort").is_none(), "add_model_config adds effort, once");
            let effort = super::effort_option(&answer, &current, &settings).map(|o| match o.kind {
                wheel_proto::ConfigKind::Select { current, .. } => current,
                _ => panic!(),
            });
            (values, current, default, effort)
        };
        let set = json!({"effective": {"model": "sonnet"}, "applied": {"model": "claude-sonnet-5-5", "effort": "medium"}});
        assert_eq!(read(set, None), (vec!["opus".into(), "sonnet".into(), "haiku".into()], "sonnet".into(), vec!["sonnet".into()], Some("medium".into())));
        let unset = json!({"effective": {}, "applied": {"model": "claude-opus-5-5"}});
        assert_eq!(read(unset, None).1, "opus");
        let other = json!({"effective": {"model": "sonnet"}, "applied": {"model": "claude-haiku-5-5", "effort": "low"}});
        let (_, current, default, effort) = read(other, Some("haiku"));
        assert_eq!((current.as_str(), default, effort), ("haiku", vec!["sonnet".to_string()], None));
        let wide = json!({"effective": {"model": "opus[1m]"}, "applied": {"model": "claude-opus-5-5", "effort": "high"}});
        let (values, current, default, effort) = read(wide, None);
        assert_eq!(values[0], "opus[1m]");
        assert_eq!((current.as_str(), default, effort), ("opus[1m]", vec!["opus[1m]".to_string()], Some("high".into())));
        let env = json!({"effective": {}, "applied": {"model": "claude-haiku-5-5"}});
        assert_eq!(read(env, None).2, ["haiku"]);
        let models = vec![("opus".to_string(), "claude-opus-5-5".to_string())];
        assert!(super::resolves_to(&models, "opus[1m]", "claude-opus-5-5"));
        assert!(!super::resolves_to(&models, "opus", "claude-sonnet-5-5"));
    }

    #[test]
    fn a_model_offered_only_with_a_context_suffix_keeps_its_controls() {
        let answer = json!({"models": [{"value": "opus[1m]", "resolvedModel": "claude-opus-5-5[1m]", "supportsFastMode": true, "supportedEffortLevels": ["low", "high"]}]});
        let settings = json!({"applied": {"effort": "high"}});
        assert!(super::effort_option(&answer, "opus[1m]", &settings).is_some());
        assert!(super::has_fast_mode(&answer, "opus[1m]"));
        let models = vec![("opus[1m]".to_string(), "claude-opus-5-5[1m]".to_string())];
        assert!(super::resolves_to(&models, "opus[1m]", "claude-opus-5-5"));
    }

    #[test]
    fn style_and_fast_mode_controls_read_what_the_agent_reports() {
        let answer = json!({"available_output_styles": ["default", "Concise"], "output_style": "default",
            "models": [{"value": "opus", "resolvedModel": "claude-opus-5-5", "supportsFastMode": true}, {"value": "haiku", "resolvedModel": "claude-haiku-5-5"}]});
        let current = |option: wheel_proto::ConfigOption| match option.kind {
            wheel_proto::ConfigKind::Select { current, choices } => (current, choices.len()),
            _ => panic!(),
        };
        let style = super::style_option(&answer, &json!({"effective": {"outputStyle": "Concise"}})).unwrap();
        assert_eq!(current(style), ("Concise".into(), 2));
        assert!(super::has_fast_mode(&answer, "opus[1m]"));
        assert!(!super::has_fast_mode(&answer, "haiku"));
        assert_eq!(current(super::fast_option("off", false)), ("off".into(), 2));
        assert_eq!(current(super::fast_option("on", true)), ("on".into(), 2));
        assert_eq!(current(super::fast_option("off", true)), ("Claude turned it off".into(), 0));
    }

    #[test]
    fn the_prompt_hook_carries_the_voice_line_only_while_voice_is_on() {
        let request = json!({"subtype": "hook_callback", "callback_id": "wheel_voice", "input": {"hook_event_name": "UserPromptSubmit"}});
        let voice = crate::driver::VoiceContext::default();
        voice.set(true);
        voice.set_heard("One.".into());
        let told = super::hook_answer(&request, &voice);
        let context = told["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
        assert!(context.starts_with(super::VOICE_LINE) && context.contains("read to them was: \"One.\""), "{context}");
        // What was heard is told once.
        let on = super::hook_answer(&request, &voice);
        assert_eq!(on["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit");
        assert_eq!(on["hookSpecificOutput"]["additionalContext"], super::VOICE_LINE);
        assert_eq!(super::hook_answer(&request, &Default::default()), json!({}));
        let other = json!({"subtype": "hook_callback", "callback_id": "hook_7"});
        assert_eq!(super::hook_answer(&other, &voice), json!({}));
    }

    #[test]
    fn a_command_with_its_own_settings_gets_no_second_one() {
        use crate::driver::{Conversation, Launch};
        let settings = |command: &str| {
            let launch = Launch {
                agent: crate::resume::Harness::Claude,
                command: command.into(),
                cwd: "/work/proj".into(),
                config_dir: None,
                brief: None,
                env: Vec::new(),
                conversation: Conversation::New("id".into()),
                model: None,
                permissions: Default::default(),
                voice: Default::default(),
                voice_agent: false,
                uploads: None,
            };
            super::arguments(&launch, None).iter().filter(|a| *a == "--settings").count()
        };
        assert_eq!(settings("claude"), 1);
        assert_eq!(settings("claude --settings /s.json"), 0);
        assert_eq!(settings("claude --settings=/s.json"), 0);
    }

    #[test]
    fn a_fork_resumes_the_source_as_a_copy_stopped_at_the_message() {
        use crate::driver::{Conversation, Launch};
        let launch = |turns| Launch {
            agent: crate::resume::Harness::Claude,
            command: "claude".into(),
            cwd: "/work/proj".into(),
            config_dir: None,
            brief: None,
            env: Vec::new(),
            conversation: Conversation::Fork { from: "src".into(), turns, id: "new".into() },
            model: None,
            permissions: Default::default(),
            voice: Default::default(),
            voice_agent: false,
            uploads: None,
        };
        let cut = super::arguments(&launch(1), Some("a1b"));
        let at = cut.iter().position(|a| a == "--resume-session-at").unwrap();
        assert_eq!(cut[at + 1], "a1b");
        let resume = cut.iter().position(|a| a == "--resume").unwrap();
        assert_eq!(cut[resume + 1], "src");
        let named = cut.iter().position(|a| a == "--session-id").unwrap();
        assert_eq!(cut[named + 1], "new");
        assert!(cut.contains(&"--fork-session".to_string()));
        let whole = super::arguments(&launch(2), None);
        assert!(whole.contains(&"--fork-session".to_string()));
        assert!(!whole.contains(&"--resume-session-at".to_string()));
    }

    #[test]
    fn an_agent_never_runs_perm_answer_unasked() {
        use crate::driver::{Conversation, Launch};
        let launch = Launch {
            agent: crate::resume::Harness::Claude,
            command: "claude".into(),
            cwd: "/work/proj".into(),
            config_dir: None,
            brief: Some("brief".into()),
            env: Vec::new(),
            conversation: Conversation::New("c".into()),
            model: None,
            permissions: Default::default(),
            voice: Default::default(),
            voice_agent: false,
            uploads: None,
        };
        let args = super::arguments(&launch, None);
        let at = args.iter().position(|a| a == "--allowedTools").unwrap();
        assert_eq!(args[at + 1], super::ALLOWED);
        let at = args.iter().position(|a| a == "--disallowedTools").unwrap();
        assert_eq!(args[at + 1], super::DISALLOWED);
    }

    #[test]
    fn an_agent_may_read_uploads_without_asking() {
        use crate::driver::{Conversation, Launch};
        let launch = Launch {
            agent: crate::resume::Harness::Claude,
            command: "claude".into(),
            cwd: "/tmp".into(),
            config_dir: None,
            brief: None,
            env: Vec::new(),
            conversation: Conversation::New("c".into()),
            model: None,
            permissions: Default::default(),
            voice: Default::default(),
            voice_agent: false,
            uploads: Some("/support/uploads".into()),
        };
        let args = super::arguments(&launch, None);
        let at = args.iter().position(|a| a == "--add-dir").expect("--add-dir");
        assert_eq!(args[at + 1], "/support/uploads");
    }

    #[test]
    fn a_voice_agent_has_no_tools_and_its_brief_replaces_the_system_prompt() {
        use crate::driver::{Conversation, Launch};
        let launch = Launch {
            agent: crate::resume::Harness::Claude,
            command: "claude".into(),
            cwd: "/tmp".into(),
            config_dir: None,
            brief: Some("speak".into()),
            env: Vec::new(),
            conversation: Conversation::New("c".into()),
            model: Some("haiku".into()),
            permissions: Default::default(),
            voice: Default::default(),
            voice_agent: true,
            uploads: Some("/u/p1".into()),
        };
        let args = super::arguments(&launch, None);
        let after = |flag: &str| args.iter().position(|a| a == flag).map(|at| args[at + 1].as_str());
        assert_eq!(after("--tools"), Some(""));
        assert_eq!(after("--setting-sources"), Some(""));
        assert_eq!(after("--system-prompt"), Some("speak"));
        assert_eq!(after("--model"), Some("haiku"));
        assert!(args.iter().any(|a| a == "--no-session-persistence") && args.iter().any(|a| a == "--strict-mcp-config"));
        assert!(!args.iter().any(|a| a == "--allowedTools" || a == "--append-system-prompt" || a == "--add-dir"), "{args:?}");
    }

    #[test]
    fn a_block_the_stream_carried_is_not_sent_again() {
        let mut s = Streamed::default();
        s.push(0, "");
        s.push(1, "Tea is ");
        s.push(1, "old.");
        assert_eq!(s.take_rest(""), Rest::Nothing);
        assert_eq!(s.take_rest("Tea is old."), Rest::Nothing);
    }

    #[test]
    fn a_whole_block_trimmed_shorter_than_the_stream_is_not_sent_again() {
        let mut s = Streamed::default();
        s.push(0, "First.\n\n");
        s.push(2, "Second.");
        assert_eq!(s.take_rest("First."), Rest::Nothing);
        s.skip();
        assert_eq!(s.take_rest("Second."), Rest::Nothing);
    }

    #[test]
    fn only_what_the_stream_missed_is_sent() {
        let mut s = Streamed::default();
        s.push(0, "Hello");
        assert_eq!(s.take_rest("Hello world"), Rest::Missed(" world"));
        assert_eq!(s.take_rest("never streamed"), Rest::Missed("never streamed"));
    }

    #[test]
    fn a_block_that_differs_replaces_what_streamed() {
        let mut s = Streamed::default();
        s.push(0, "abc def");
        assert_eq!(s.take_rest("abc xyz"), Rest::Revised { streamed: "abc def".into() });
    }

    #[test]
    fn a_command_splits_into_words_as_a_shell_would() {
        assert_eq!(words("claude"), ["claude"]);
        assert_eq!(
            words(r#"'/My Tools/claude' --flag "a b" c\ d"#),
            ["/My Tools/claude", "--flag", "a b", "c d"]
        );
        assert_eq!(words(r#"x "" y"#), ["x", "", "y"]);
        assert!(words("  ").is_empty());
    }
}

/// What a background command or subagent call said about itself, kept by its tool call id until
/// its task names that id.
#[derive(Default, Clone)]
struct BackgroundCall {
    command: Option<String>,
    output_path: Option<String>,
    shell: bool,
    /// The phases a `Workflow` call's script declares.
    phases: Vec<String>,
    /// The call's result has arrived, so a missing output file is known to be missing.
    answered: bool,
}

/// The background tasks Claude Code has running, built from `background_tasks_changed` (the set),
/// `task_started` (the call that started a task), `task_progress` (a subagent's progress), and the
/// `run_in_background` tool call with its result (the command, and the file it writes to) or the
/// `Workflow` call (the phases its script declares).
#[derive(Default)]
struct Background {
    tasks: Vec<wheel_proto::BackgroundTask>,
    calls: HashMap<String, BackgroundCall>,
    /// `task_started`, `task_progress` and `task_notification` messages for a task the set has not
    /// listed yet, applied when it does.
    early: HashMap<String, Vec<Value>>,
}

impl Background {
    fn list(&self) -> Vec<wheel_proto::BackgroundTask> {
        self.tasks.clone()
    }

    /// Note a tool call that runs in the background; true when a running task gained from it.
    fn call(&mut self, block: &Value) -> bool {
        // A workflow runs in the background without saying so.
        if block["type"] != "tool_use" || (block["input"]["run_in_background"] != true && block["name"] != "Workflow") {
            return false;
        }
        let Some(id) = block["id"].as_str() else { return false };
        let input = &block["input"];
        let shell = block["name"] == "Bash";
        let command = input["command"].as_str().or(input["prompt"].as_str()).map(String::from);
        let call = self.calls.entry(id.to_string()).or_default();
        call.command = command;
        call.shell = shell;
        if block["name"] == "Workflow" {
            let meta = workflow_meta(input).unwrap_or_default();
            call.phases = meta["phases"].as_array().into_iter().flatten().filter_map(|p| p["title"].as_str().map(String::from)).collect();
        }
        self.link(id)
    }

    /// Read the output file a background command's result names; true when a running task gained it.
    fn results(&mut self, content: &Value, pid: u32) -> bool {
        let mut changed = false;
        for block in content.as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result") {
            let Some(id) = block["tool_use_id"].as_str() else { continue };
            let Some(call) = self.calls.get_mut(id) else { continue };
            call.answered = true;
            let text = match &block["content"] {
                Value::String(text) => text.clone(),
                Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
                _ => String::new(),
            };
            match output_file_named(&text) {
                Some(path) => call.output_path = Some(path),
                None if call.shell => {
                    let start: String = text.chars().take(200).collect();
                    tracing::warn!(pid, call = id, result = %start, "background task output file not named");
                }
                None => {}
            }
            changed |= self.link(id);
        }
        changed
    }

    /// Copy what the call `id` said onto the task it started; true when that changed the task.
    fn link(&mut self, id: &str) -> bool {
        let Some(call) = self.calls.get(id) else { return false };
        let Some(task) = self.tasks.iter_mut().find(|t| t.call.as_deref() == Some(id)) else { return false };
        let before = task.clone();
        if !call.phases.is_empty() {
            let reported = std::mem::replace(&mut task.phases, call.phases.clone());
            add_phases(&mut task.phases, reported.iter().map(String::as_str));
        }
        if call.command.is_some() {
            task.command.clone_from(&call.command);
        }
        if call.output_path.is_some() {
            task.output_path.clone_from(&call.output_path);
        }
        if call.shell && call.answered && task.output_path.is_none() {
            task.output_error = Some("Claude Code named no output file for this command".into());
        } else {
            task.output_error = None;
        }
        *task != before
    }

    /// Take the whole set from `background_tasks_changed`: tasks it lists stay or join, stamped
    /// with the time they first appear; tasks it leaves out have ended.
    fn set(&mut self, message: &Value, pid: u32) {
        let now = now_ms();
        let live: Vec<&Value> = message["tasks"]
            .as_array()
            .map(|tasks| tasks.iter().filter(|t| t["ambient"] != true).collect())
            .unwrap_or_default();
        let mut next = Vec::with_capacity(live.len());
        for listed in live {
            let id = listed["task_id"].as_str().unwrap_or_default().to_string();
            let mut task = self.tasks.iter().find(|t| t.id == id && !id.is_empty()).cloned().unwrap_or_else(|| {
                // Only a command writes its output to a file; every other kind (a subagent, a
                // workflow, a remote agent) reports progress instead.
                let kind = match listed["task_type"].as_str() {
                    None | Some("local_bash") => wheel_proto::TaskKind::Shell,
                    Some(_) => wheel_proto::TaskKind::Agent,
                };
                tracing::info!(pid, task = %id, ?kind, "background task started");
                wheel_proto::BackgroundTask { id: id.clone(), kind, started_ms: now, ..Default::default() }
            });
            let description = listed["description"].as_str().unwrap_or_default();
            task.name = match listed["subagent_type"].as_str() {
                Some(agent) if !description.is_empty() => format!("{agent}: {description}"),
                Some(agent) => agent.to_string(),
                None => description.to_string(),
            };
            next.push(task);
        }
        let early: Vec<Value> = next.iter().filter_map(|t| self.early.remove(&t.id)).flatten().collect();
        // Messages for tasks that never get listed are not kept forever.
        if self.early.len() > 64 {
            self.early.clear();
        }
        for gone in self.tasks.iter().filter(|t| !next.iter().any(|n| n.id == t.id)) {
            tracing::info!(pid, task = %gone.id, call = gone.call.as_deref().unwrap_or("-"), "background task ended");
        }
        self.calls.retain(|id, _| next.iter().any(|t| t.call.as_deref() == Some(id.as_str())) || !self.tasks.iter().any(|t| t.call.as_deref() == Some(id.as_str())));
        self.tasks = next;
        for message in early {
            self.update(&message, pid);
        }
    }

    /// Apply `task_started`, `task_progress` or `task_notification` to its task; true when it changed.
    fn update(&mut self, message: &Value, pid: u32) -> bool {
        let Some(id) = message["task_id"].as_str() else { return false };
        let Some(task) = self.tasks.iter_mut().find(|t| t.id == id) else {
            self.early.entry(id.to_string()).or_default().push(message.clone());
            return false;
        };
        let before = task.clone();
        if let Some(call) = message["tool_use_id"].as_str() {
            task.call = Some(call.to_string());
        }
        if let Some(prompt) = message["prompt"].as_str() {
            task.command.get_or_insert_with(|| prompt.to_string());
        }
        if let Some(path) = message["output_file"].as_str() {
            task.output_path = Some(path.to_string());
        }
        let usage = &message["usage"];
        if let Some(n) = usage["tool_uses"].as_u64() {
            task.tool_uses = Some(n as u32);
        }
        if let Some(n) = usage["total_tokens"].as_u64() {
            task.tokens = Some(n);
        }
        if let Some(tool) = message["last_tool_name"].as_str() {
            task.last_tool = Some(tool.to_string());
        }
        if let Some(summary) = message["summary"].as_str().filter(|s| !s.is_empty()) {
            task.summary = Some(summary.to_string());
        }
        // Sent only when it changed, so a message without it keeps the last one.
        if let Some(rows) = message["workflow_progress"].as_array() {
            task.steps = workflow_steps(rows);
            add_phases(&mut task.phases, rows.iter().filter(|r| r["type"] == "workflow_phase").filter_map(|r| r["title"].as_str()));
        }
        let call = task.call.clone();
        let mut changed = *task != before;
        if let Some(call) = call {
            changed |= self.link(&call);
        }
        if changed {
            tracing::info!(pid, task = id, subtype = message["subtype"].as_str().unwrap_or("-"), "background task progress");
        }
        changed
    }
}

/// Append the phase titles `phases` does not hold yet.
fn add_phases<'a>(phases: &mut Vec<String>, more: impl Iterator<Item = &'a str>) {
    for title in more {
        if !phases.iter().any(|p| p == title) {
            phases.push(title.to_string());
        }
    }
}

/// A workflow's agents from its `workflow_progress` rows: each `workflow_agent` row with the
/// title of its phase (its own `phaseTitle`, else the `workflow_phase` row of its `phaseIndex`).
fn workflow_steps(rows: &[Value]) -> Vec<wheel_proto::TaskStep> {
    use wheel_proto::StepState;
    let phase_title = |index: u64| {
        rows.iter().find(|r| r["type"] == "workflow_phase" && r["index"].as_u64() == Some(index)).and_then(|r| r["title"].as_str()).map(String::from)
    };
    rows.iter()
        .filter(|r| r["type"] == "workflow_agent")
        .map(|r| {
            // Claude Code counts an agent as started once it has a start time, has never queued,
            // or has used tokens; until then a `start` row is waiting for a slot.
            let started = !r["startedAt"].is_null() || r["queuedAt"].is_null() || r["tokens"].as_u64().unwrap_or(0) > 0;
            let state = match r["state"].as_str() {
                Some("done") => StepState::Done,
                Some("error") => StepState::Failed,
                Some("start") if !started => StepState::Queued,
                _ => StepState::Running,
            };
            wheel_proto::TaskStep {
                label: r["label"].as_str().unwrap_or_default().to_string(),
                phase: r["phaseTitle"].as_str().map(String::from).or_else(|| r["phaseIndex"].as_u64().and_then(phase_title)),
                state,
                tokens: r["tokens"].as_u64(),
                model: r["model"].as_str().map(String::from),
                started_ms: r["startedAt"].as_u64(),
                duration_ms: r["durationMs"].as_u64(),
            }
        })
        .collect()
}

/// How a `task_notification` says its task ended: its `status`, and the exit code its summary
/// names ("Background command \"build\" failed (exit code 2)"). None for any other message, or a
/// status that is not an end.
fn task_end(message: &Value) -> Option<wheel_proto::TaskEnd> {
    use wheel_proto::TaskStatus;
    if message["subtype"] != "task_notification" {
        return None;
    }
    let status = match message["status"].as_str()? {
        "completed" => TaskStatus::Completed,
        "failed" => TaskStatus::Failed,
        "killed" | "stopped" | "cancelled" => TaskStatus::Stopped,
        _ => return None,
    };
    let summary = message["summary"].as_str().unwrap_or_default();
    let exit_code = summary.rsplit_once("(exit code ").and_then(|(_, rest)| {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
        digits.parse().ok()
    });
    Some(wheel_proto::TaskEnd { status, exit_code, ended_ms: now_ms() })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The file Claude Code says a background command writes to, from its result's text: "Output is
/// being written to: <path>." It sends the path as a field only when the task ends.
fn output_file_named(text: &str) -> Option<String> {
    let (_, rest) = text.split_once("Output is being written to: ")?;
    // The path runs to the sentence's end: a full stop before a space, a line break, or the text's end.
    let end = [rest.find(". "), rest.find(".\n"), rest.find('\n')].into_iter().flatten().min().unwrap_or(rest.len());
    let path = rest[..end].trim();
    let path = if end == rest.len() { path.strip_suffix('.').unwrap_or(path) } else { path };
    (!path.is_empty()).then(|| path.to_string())
}
