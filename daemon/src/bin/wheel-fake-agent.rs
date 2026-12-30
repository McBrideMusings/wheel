//! A scripted stand-in for Claude Code, so tests never call a real model. Run as
//! `wheel-fake-agent [own flags] --print … --input-format stream-json --output-format stream-json
//! [--session-id <id> | --resume <id>]` it speaks the stream-json wire `claude --print` does, and
//! keeps each conversation where Claude Code would: `$CLAUDE_CONFIG_DIR/projects/<cwd, every
//! non-alphanumeric character a ->/<id>.jsonl` (`~/.claude` when the variable is unset), one
//! transcript line per user and assistant message and a `turn_duration` entry when a turn is over,
//! in Claude Code's own shape. A conversation is
//! written out when its first prompt arrives; `--resume` of an id with no transcript exits 1, as
//! Claude Code does. Each user and assistant line carries a `uuid`. `--resume <from>
//! --fork-session --session-id <id>` copies conversation `from` into `id` before it starts, and
//! with `--resume-session-at <uuid>` the copy ends at the line with that uuid, as Claude Code's
//! fork does.
//!
//! A user message that carries a `uuid` is echoed back with `isReplay: true` when the process takes
//! it in, as Claude Code does under `--replay-user-messages`. A message that arrives while a turn
//! runs is taken in after that turn's reply, into the same turn, which then ends with one `result`;
//! `cancel_async_message` withdraws one not taken in yet (`cancelled` says whether it was still
//! waiting), and `priority: "now"` interrupts the running turn and runs the message as a turn of
//! its own.
//!
//! It answers `initialize` with three models (`default`, `sonnet`, `haiku`) and permission mode
//! `default` (or the `--permission-mode` it was started with), takes `set_permission_mode` (`default`, `acceptEdits`, `plan`, `auto`, `dontAsk`) and
//! `apply_flag_settings` (`sonnet` alone has effort levels, which `get_settings` reports, and fast mode) and
//! `set_model` for those values and refuses any other (answering 3 s late when its config directory
//! holds a file `slow-model`; `initialize` is not answered while it holds a file `hold-start`), and stops the running turn on `interrupt`:
//! the turn ends at its next step with `[Request interrupted by user]`. Each prompt
//! `{"type":"user","message":{"content":…}}` gets the reply `echo: <prompt>`, streamed as text
//! deltas, then a `result` whose usage reports a 200,000-token window: 10,000 tokens used per turn
//! the process has answered, 190,000 when the prompt contains `context full` and 8,000 when it
//! contains `context compacted`. Before the echo, a prompt containing:
//! - "show setup" reports `setup: config_dir=<CLAUDE_CONFIG_DIR>` (`-` when unset), then `brief:
//!   <the first line of --append-system-prompt>` and `seat: <its line starting "You are the ">`,
//!   each `-` when there is none, then `artifacts: <the lines of the brief's artifacts section
//!   joined by " | ">` (`-` when there is none), then `wheel: env=… space=… pane=… url=… token_file=… path=…
//!   allowed=…`: the `WHEEL_*` variables, the first `PATH` entry, and `--allowedTools` and
//!   `--disallowedTools` as `<allowed> denied=<disallowed>`, each `-` when unset;
//! - "slow start" (sent with a `uuid`) is held unread for up to five seconds; an `interrupt`
//!   meanwhile drops it, names it in `still_queued` and ends the turn with nothing of it kept;
//! - "slow hooks" is off the queue but unechoed for up to five seconds; an `interrupt` meanwhile
//!   names nothing in `still_queued` and ends the turn with nothing of it kept;
//! - "dropped by the agent" (sent with a `uuid`) is dropped unread the first time the process
//!   would take it in: no echo, only a `command_lifecycle` naming it `cancelled`, as Claude Code
//!   reports a queued message it drops; a later copy of the same text runs;
//! - "show model" reports `model: <the --model flag>` (`-` when there is none);
//! - "show voice" fires the `UserPromptSubmit` hooks `initialize` registered, as Claude Code does
//!   before each prompt, and reports `voice: <the first five words of their additionalContext>`
//!   (`-` when they added none, `no hook` when none is registered);
//! - a line "guarded <Tool> <path or command>" calls `Write`, `Edit` or `NotebookEdit` on the path,
//!   or `Bash` with the command, as tool call "call-guarded"; it asks permission only when the
//!   `--settings` JSON lists the tool under `permissions.ask`, and reports `guarded <Tool>: ran
//!   unasked`, or `guarded <Tool>: <allow|deny>` followed by ` message=<message>` when the answer
//!   carried one;
//! - a line "write file <path>" waits 300 ms, calls `Write` on the path as tool call
//!   "call-write-<path>", really writes `written by <session id>` there, and finishes the call 300
//!   ms later, so two agents given it at once are mid-turn together;
//! - "permission" calls Bash `rm -rf build` as tool call "call-1", asks permission for it with a
//!   `can_use_tool` request suggesting a rule that allows Bash for the session, and reports
//!   `permission: <allow|deny>`, followed by ` always` when the answer took the rule; "described"
//!   adds `description`, `decision_reason` and `blocked_path` to the request and the input's
//!   `description`; "long" asks for a many-line command with one very long line; "nosuggest" omits `permission_suggestions`; "twice" asks a second command
//!   (`rm -rf dist`) and reports `permission again: <answer>`, or `skipped` when a rule from an
//!   earlier "always" answer in the same turn covers it, as Claude Code treats a session rule; a line
//!   "finish when <file>" keeps an answered call running until the file exists;
//! - "question" calls AskUserQuestion as "call-8" with two questions, "Which color?" (Red, Blue) and
//!   "Which size?" (Small, Large), asks permission for it, and reports `question: <allow|deny>`,
//!   followed by ` answers=<the answers object>` when the answer carried one;
//! - "diff" calls Edit on `src/a.rs` (`one\n` -> `two\n`) as "call-2", whose result is `edited
//!   src/a.rs`;
//! - "show tools" thinks, then one of each tool kind: Read `src/model.go`, Grep `addSuggestions` in
//!   `src/model_test.go`, Glob, Edit `src/styles.go`, Write `src/new.go`, Bash with a description,
//!   Bash `make build` that fails (error result), WebFetch, Skill, Task and an MCP tool;
//! - "edit N files" edits `src/file-1.go` to `src/file-N.go` as "ef-1" to "ef-N", each `old i\n` ->
//!   `new i\nextra\n` (+2 -1 a file);
//! - "reflect" thinks `pondering ` then `the question`;
//! - "then wake" ends the turn, then starts one of its own that asks permission, as Claude Code does when a subagent finishes;
//! - "switch mode" moves to plan mode on its own (`system/status` with `permissionMode`);
//! - "work slowly" works the way a real turn paces itself: a thought in three deltas 0.5 s apart,
//!   then "call-3" reading `src/main.rs` (done after 1 s), "call-4" grepping `parse_args` (done
//!   after 0.5 s) and "call-5" running `cargo test -p parser` (done after 6 s, or the number of
//!   seconds after "work slowly");
//! - "work gaps" leaves stretches where nothing arrives: a thought in three deltas 0.5 s apart, 3 s
//!   of nothing, "gap-1" reading `src/main.rs`, 4 s of nothing, "gap-2" running `cargo test -p
//!   parser` for 4 s, 4 s of nothing, then the reply `The tests pass. Nothing else needs
//!   changing.` in three parts 2.5 s apart;
//! - "hold first N" says nothing for N ms (3000 without a number) before the rest of the turn;
//! - "hold until PATH" says nothing until the file PATH exists, then runs the turn;
//! - "die now" exits with status 3 mid-turn.
//!
//! "write mid-turn" answers with a long text block whose stream events stop after the first few
//! words (the whole message carries all of it), a tool call, and a closing text `closing words`.
//!
//! Started as a voice agent (`--tools ""`), it answers every prompt with one sentence instead:
//! `Voice says: <the prompt's second line>.`, streamed a word at a time, after 3 s of nothing when
//! the prompt contains "slow voice" (an `interrupt` meanwhile ends the turn with nothing said), and
//! with `--no-session-persistence` it keeps no transcript.
//!
//! "narrate" writes `Looking at the parser.`, waits 1.5 s, reads `src/parser.rs` as call "call-8",
//! waits 1.5 s more, then replies `The parser is fine.`; an interrupt in a wait ends the turn there.
//!
//! "write rewritten" streams `See a.rs, then go.` and sends a whole message reading
//! `See /w/a.rs , then go.`, as a display hook leaves it.
//!
//! After the echo, "then a tool" ends the turn on tool call "call-6" reading `src/last.rs`.
//!
//! With `--replay <dump.json>` every prompt is answered instead by a recorded conversation: the
//! `text`, `tool_call` and `tool_update` events of a `wheel agent read --json` dump from its first
//! turn on, each sent after the gap it had when recorded. `--replay-secs <n>` stops the replay `n`
//! seconds after that first turn started.
//!
//! Given `app-server` it is a stand-in for `codex app-server` instead, and run under the name
//! `codex` for the Codex TUI; see `wheel-fake-agent/codex.rs`.
//!
//! Given `--mode rpc` it is a stand-in for `pi --mode rpc`; see `wheel-fake-agent/pi.rs`.
//!
//! Run under the name `claude` without `--print`, it is a stand-in for the Claude Code TUI in a
//! terminal: `--resume <id>` or `--session-id <id>` names the session, else it makes up an id. It
//! prints each kept turn as `> <prompt>` and its reply, then `claude-fake <id> ready`, then
//! answers each line read with `echo: <line>` and keeps the turn, until `/exit` or the end of its
//! input.

#[path = "wheel-fake-agent/codex.rs"]
mod codex;
#[path = "wheel-fake-agent/pi.rs"]
mod pi;

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{mpsc, oneshot, Notify};

const MODES: [&str; 5] = ["default", "acceptEdits", "plan", "auto", "dontAsk"];
/// Each model's value, the model it resolves to, and its name.
const MODELS: [(&str, &str, &str); 3] = [
    ("default", "fake-default", "Default"),
    ("sonnet", "fake-sonnet", "Sonnet"),
    ("haiku", "fake-haiku", "Haiku"),
];
const WINDOW: u64 = 200_000;

/// The flags `claude --print` takes that carry a value.
const VALUED: [&str; 16] = [
    "--settings",
    "--system-prompt",
    "--resume-session-at",
    "--tools",
    "--setting-sources",
    "--permission-mode",
    "--input-format",
    "--output-format",
    "--permission-prompts",
    "--permission-prompt-tool",
    "--session-id",
    "--resume",
    "--append-system-prompt",
    "--allowedTools",
    "--disallowedTools",
    "--model",
];

/// Where Claude Code keeps conversations for the directory this process runs in.
fn store_dir() -> PathBuf {
    let home = std::env::var("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".claude")
        });
    let cwd = std::env::current_dir().unwrap_or_default();
    let project: String = cwd
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    home.join("projects").join(project)
}

/// Set by `--no-session-persistence`: nothing is written to the store.
static EPHEMERAL: AtomicBool = AtomicBool::new(false);

fn transcript(id: &str) -> PathBuf {
    store_dir().join(format!("{id}.jsonl"))
}

/// Append one entry to conversation `id`'s transcript, creating it on the first. A user or
/// assistant entry gets a `uuid`, as Claude Code gives each message one.
fn keep(id: &str, mut entry: Value) {
    if EPHEMERAL.load(Ordering::SeqCst) {
        return;
    }
    entry["sessionId"] = json!(id);
    if matches!(entry["type"].as_str(), Some("user" | "assistant")) && entry["uuid"].is_null() {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        entry["uuid"] = json!(format!("{}-{:06x}", made_up_id(), NEXT.fetch_add(1, Ordering::SeqCst)));
    }
    let path = transcript(id);
    let _ = std::fs::create_dir_all(store_dir());
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        append_line(&mut file, &entry);
    }
}

/// One write per line: wheeld SIGKILLs a stand-in mid-turn, and `writeln!` writes a value piece
/// by piece, so the kill would leave half a line for the next process to append to.
fn append_line(file: &mut std::fs::File, entry: &Value) {
    let _ = file.write_all(format!("{entry}\n").as_bytes());
}

fn user_entry(content: Value) -> Value {
    json!({"type": "user", "message": {"role": "user", "content": content}, "parent_tool_use_id": null})
}

/// The entry Claude Code writes once a turn, stop hooks included, is over.
fn turn_over() -> Value {
    json!({"type": "system", "subtype": "turn_duration"})
}

/// Copy conversation `from` into `to`, through the line whose uuid is `at` when one is given. A
/// uuid the conversation does not hold exits 1 with nothing copied, so a fork cut at the wrong
/// message fails where it is asked for.
fn fork(from: &str, to: &str, at: Option<&str>) {
    let text = std::fs::read_to_string(transcript(from)).unwrap_or_default();
    let entries: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let end = match at {
        Some(at) => match entries.iter().position(|e| e["uuid"].as_str() == Some(at)) {
            Some(i) => i + 1,
            None => {
                eprintln!("No message found with uuid {at} in session {from}");
                std::process::exit(1);
            }
        },
        None => entries.len(),
    };
    for entry in entries.into_iter().take(end) {
        keep(to, entry);
    }
}

fn made_up_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{:08x}-0000-4000-8000-{:012x}",
        std::process::id(),
        nanos & 0xffff_ffff_ffff
    )
}

/// The Claude Code TUI stand-in: see the module's last paragraph.
fn claude_tui() -> std::io::Result<()> {
    use std::io::BufRead;
    let mut args = std::env::args().skip(1);
    let mut session = None;
    while let Some(arg) = args.next() {
        if arg == "--resume" || arg == "--session-id" {
            session = args.next();
        }
    }
    let session = session.unwrap_or_else(made_up_id);
    let mut out = std::io::stdout();
    for line in std::fs::read_to_string(transcript(&session))
        .unwrap_or_default()
        .lines()
    {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match (entry["type"].as_str(), &entry["message"]["content"]) {
            (Some("user"), Value::String(prompt)) => writeln!(out, "> {prompt}")?,
            (Some("attachment"), _) => {
                if let Some(prompt) = entry["attachment"]["prompt"].as_str() {
                    writeln!(out, "> {prompt}")?;
                }
            }
            (Some("assistant"), Value::Array(blocks)) => {
                for text in blocks.iter().filter_map(|b| b["text"].as_str()) {
                    writeln!(out, "{text}")?;
                }
            }
            _ => {}
        }
    }
    writeln!(out, "claude-fake {session} ready")?;
    out.flush()?;
    for line in std::io::stdin().lock().lines() {
        let prompt = line?.trim().to_string();
        if prompt == "/exit" {
            break;
        }
        if prompt.is_empty() {
            continue;
        }
        let reply = format!("echo: {prompt}");
        keep(&session, user_entry(json!(prompt)));
        keep(
            &session,
            json!({"type": "assistant", "message": {"role": "assistant", "model": "fake-default", "stop_reason": "end_turn", "content": [{"type": "text", "text": reply}]}}),
        );
        keep(&session, turn_over());
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    Ok(())
}

/// Writes stdout lines whole, from every task.
#[derive(Clone)]
struct Out(Arc<Mutex<std::io::Stdout>>);

impl Out {
    fn send(&self, line: Value) {
        let mut out = self.0.lock().unwrap();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

/// What the process is set to and has been told.
struct State {
    mode: Mutex<String>,
    model: Mutex<String>,
    effort: Mutex<Option<String>>,
    /// Permission answers waiting, by the request id this process asked under.
    answers: Mutex<HashMap<String, oneshot::Sender<String>>>,
    /// Rules an "always" answer added, as `(tool, ruleContent)`; a call one matches is not asked.
    rules: Mutex<Vec<(String, Option<String>)>>,
    /// The message of the last refusal that carried one.
    refusal: Mutex<Option<String>>,
    interrupted: AtomicBool,
    interrupt: Notify,
    /// How many user messages the reader has read; each `Prompt` carries its place in that count.
    read: AtomicU64,
    /// Whether a turn runs, and the `read` count at an interrupt that came while none ran: that
    /// interrupt is for a prompt already read and not yet started, so its turn starts interrupted.
    gate: Mutex<(bool, Option<u64>)>,
    /// The ids of messages read from stdin and not taken in yet.
    waiting: Mutex<HashSet<String>>,
    /// The id of a "slow start" prompt that has not been taken in yet: an interrupt now drops it.
    starting: Mutex<Option<String>>,
    /// The texts of "dropped by the agent" messages dropped once already; the next copy runs.
    dropped: Mutex<HashSet<String>>,
    /// The `UserPromptSubmit` hook callback ids `initialize` registered.
    prompt_hooks: Mutex<Vec<String>>,
}

/// A user message read from stdin.
struct Prompt {
    text: String,
    uuid: Option<String>,
    /// `priority: "now"`: it interrupts the running turn and starts its own.
    now: bool,
    /// Its place among the user messages read, from 1.
    seq: u64,
}

impl State {
    fn resolved_model(&self) -> &'static str {
        let model = self.model.lock().unwrap().clone();
        MODELS
            .iter()
            .find(|(v, _, _)| *v == model)
            .map_or("fake-default", |(_, r, _)| r)
    }
}

/// Everything one process needs to answer a turn.
struct Turn {
    out: Out,
    state: Arc<State>,
    session: String,
    message: u64,
}

impl Turn {
    /// Wait `ms`; false when the turn was interrupted first.
    async fn pause(&self, ms: u64) -> bool {
        if self.state.interrupted.load(Ordering::SeqCst) {
            return false;
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(ms)) => !self.state.interrupted.load(Ordering::SeqCst),
            _ = self.state.interrupt.notified() => false,
        }
    }

    fn line(&self, mut line: Value) {
        line["session_id"] = json!(self.session);
        line["parent_tool_use_id"] = Value::Null;
        self.out.send(line);
    }

    fn next_message(&mut self) -> String {
        self.message += 1;
        format!("msg_fake_{}_{}", std::process::id(), self.message)
    }

    /// One assistant message: its text streamed as deltas, then the whole message.
    fn say(&mut self, text: &str) {
        let id = self.next_message();
        self.line(json!({"type": "stream_event", "event": {"type": "message_start", "message": {"id": id}}}));
        for piece in text.split_inclusive(' ') {
            self.line(json!({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": piece}}}));
        }
        self.assistant(id, vec![json!({"type": "text", "text": text})], None);
    }

    /// One thought, its deltas `pause_ms` apart.
    async fn think(&mut self, pieces: &[&str], pause_ms: u64) -> bool {
        let id = self.next_message();
        self.line(json!({"type": "stream_event", "event": {"type": "message_start", "message": {"id": id}}}));
        for piece in pieces {
            self.line(json!({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": piece}}}));
            if pause_ms > 0 && !self.pause(pause_ms).await {
                return false;
            }
        }
        self.assistant(
            id,
            vec![json!({"type": "thinking", "thinking": pieces.concat()})],
            None,
        );
        true
    }

    fn assistant(&self, id: String, content: Vec<Value>, used: Option<u64>) {
        let mut message = json!({"id": id, "role": "assistant", "model": self.state.resolved_model(), "content": content});
        if let Some(used) = used {
            message["usage"] = json!({"input_tokens": used - 100, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0, "output_tokens": 100});
            message["stop_reason"] = json!("end_turn");
        }
        let entry = json!({"type": "assistant", "message": message});
        keep(&self.session, entry.clone());
        self.line(entry);
    }

    fn tool(&mut self, id: &str, name: &str, input: Value) {
        let message = self.next_message();
        self.assistant(
            message,
            vec![json!({"type": "tool_use", "id": id, "name": name, "input": input})],
            None,
        );
    }

    fn tool_done(&self, id: &str, result: &str) {
        self.tool_result(id, result, false);
    }

    fn tool_result(&self, id: &str, result: &str, is_error: bool) {
        let entry = user_entry(
            json!([{"type": "tool_result", "tool_use_id": id, "content": result, "is_error": is_error}]),
        );
        keep(&self.session, entry.clone());
        self.line(entry);
    }

    /// Fire every registered `UserPromptSubmit` hook and say the first five words of the context
    /// they add.
    async fn prompt_hooks(&self) -> String {
        let hooks = self.state.prompt_hooks.lock().unwrap().clone();
        if hooks.is_empty() {
            return "no hook".into();
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut added = Vec::new();
        for hook in hooks {
            let request = format!("fake-hook-{}", NEXT.fetch_add(1, Ordering::SeqCst));
            let (tx, rx) = oneshot::channel();
            self.state.answers.lock().unwrap().insert(request.clone(), tx);
            self.out.send(json!({"type": "control_request", "request_id": request, "request": {
                "subtype": "hook_callback", "callback_id": hook,
                "input": {"hook_event_name": "UserPromptSubmit", "prompt": ""}
            }}));
            if let Ok(context) = rx.await {
                if context != "-" {
                    added.push(context.split_whitespace().take(5).collect::<Vec<_>>().join(" "));
                }
            }
        }
        if added.is_empty() { "-".into() } else { added.join(" | ") }
    }

    /// Ask permission for tool call `id`, and wait for the answer: `allow`, `deny`, or none when
    /// the turn was interrupted first.
    ///
    /// A call a rule from an earlier "always" answer matches is allowed without asking, as Claude
    /// Code does; `extra` is merged into the request (`description`, `decision_reason`, ...), and
    /// `suggest` says whether it carries `permission_suggestions`.
    async fn ask(&self, id: &str, name: &str, input: Value, extra: Value, suggest: bool) -> Option<String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let command = input["command"].as_str().unwrap_or_default().to_string();
        let covered = self.state.rules.lock().unwrap().iter().any(|(tool, content)| {
            tool == name
                && content.as_ref().is_none_or(|c| {
                    let prefix = c.strip_suffix(":*").unwrap_or(c);
                    command.split_whitespace().next() == Some(prefix)
                })
        });
        if covered {
            return Some("skipped".into());
        }
        let request = format!("fake-perm-{}", NEXT.fetch_add(1, Ordering::SeqCst));
        let (tx, rx) = oneshot::channel();
        self.state
            .answers
            .lock()
            .unwrap()
            .insert(request.clone(), tx);
        let mut body = json!({"subtype": "can_use_tool", "tool_name": name, "input": input, "tool_use_id": id});
        if suggest {
            body["permission_suggestions"] = json!([{"type": "addRules", "rules": [{"toolName": name}], "behavior": "allow", "destination": "session"}]);
        }
        for (key, value) in extra.as_object().into_iter().flatten() {
            body[key] = value.clone();
        }
        self.out.send(json!({"type": "control_request", "request_id": request, "request": body}));
        let answer = tokio::select! {
            answer = rx => answer.ok(),
            _ = self.state.interrupt.notified() => None,
        };
        // An interrupt arriving just before the wait began is seen here instead.
        answer.filter(|_| !self.state.interrupted.load(Ordering::SeqCst))
    }
}

/// Turns this process has answered, for the context use each reply reports.
static TURNS: AtomicU64 = AtomicU64::new(0);

/// The flags this process was started with.
struct Args {
    replay: Option<Value>,
    replay_secs: f64,
    session: String,
    resume: bool,
    /// The conversation `--resume` named, which `--fork-session` copies from.
    resumed: Option<String>,
    fork: bool,
    /// The uuid of the line a fork's copy ends at (`--resume-session-at`).
    fork_at: Option<String>,
    brief: Option<String>,
    allowed: Option<String>,
    disallowed: Option<String>,
    model: Option<String>,
    permission_mode: Option<String>,
    /// The `--settings` JSON, whose `permissions.ask` names the tools a "guarded" call asks for.
    settings: Option<String>,
    /// Started with `--tools ""`, as wheeld starts a voice agent.
    voice_agent: bool,
}

async fn answer(turn: &mut Turn, args: &Args, text: &str) {
    let out_of_time = |turn: &mut Turn| {
        let entry = user_entry(json!([{"type": "text", "text": "[Request interrupted by user]"}]));
        keep(&turn.session, entry.clone());
        turn.line(entry);
    };
    if args.voice_agent {
        if text.contains("slow voice") && !turn.pause(3000).await {
            return out_of_time(turn);
        }
        let said = text.lines().nth(1).unwrap_or(text).trim().trim_end_matches(['.', '!', '?']);
        turn.say(&format!("Voice says: {said}."));
        return;
    }
    if let Some(dump) = &args.replay {
        if !replay(turn, dump, args.replay_secs).await {
            out_of_time(turn);
        }
        return;
    }
    if text.contains("die now") {
        // Simulate the agent process crashing mid-turn.
        std::process::exit(3);
    }
    // "hold first N" stays silent for N ms (default 3000) before anything else, so a client can act
    // on a turn the agent has produced no event for.
    if let Some(rest) = text.split("hold first").nth(1) {
        let ms: u64 = rest
            .split_whitespace()
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(3000);
        if !turn.pause(ms).await {
            return out_of_time(turn);
        }
    }
    if let Some(file) = text.split("hold until ").nth(1).and_then(|rest| rest.split_whitespace().next()) {
        while !std::path::Path::new(file).exists() {
            if !turn.pause(20).await {
                return out_of_time(turn);
            }
        }
    }
    if text.contains("show voice") {
        let line = turn.prompt_hooks().await;
        turn.say(&format!("voice: {line}\n"));
    }
    if text.contains("show model") {
        turn.say(&format!(
            "model: {}\n",
            args.model.as_deref().unwrap_or("-")
        ));
    }
    if text.contains("show setup") {
        let var = |k: &str| std::env::var(k).unwrap_or_else(|_| "-".into());
        let line = |pick: &dyn Fn(&str) -> bool| {
            args.brief
                .as_deref()
                .and_then(|b| b.lines().find(|l| pick(l)))
                .unwrap_or("-")
                .to_string()
        };
        let first = line(&|l: &str| !l.is_empty());
        let seat = line(&|l: &str| l.starts_with("You are the "));
        let artifacts = args
            .brief
            .as_deref()
            .and_then(|b| {
                b.split_once("Artifacts in your space")
                    .map(|(_, rest)| rest)
            })
            .map_or("-".to_string(), |rest| {
                rest.lines()
                    .skip(1)
                    .take_while(|l| !l.starts_with("You are the "))
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join(" | ")
            });
        let allowed = match (&args.allowed, &args.disallowed) {
            (None, None) => "-".to_string(),
            (a, d) => format!(
                "{} denied={}",
                a.as_deref().unwrap_or_default(),
                d.as_deref().unwrap_or_default()
            ),
        };
        turn.say(&format!(
            "setup: config_dir={}\nbrief: {first}\nseat: {seat}\nartifacts: {artifacts}\nwheel: env={} space={} pane={} url={} token_file={} path={} allowed={allowed}\n",
            var("CLAUDE_CONFIG_DIR"),
            var("WHEEL_ENV"),
            var("WHEEL_SPACE"),
            var("WHEEL_PANE"),
            var("WHEEL_URL"),
            var("WHEEL_TOKEN_FILE"),
            std::env::var("PATH").unwrap_or_default().split(':').next().unwrap_or("-"),
        ));
    }
    if let Some(which) = text.lines().find_map(|l| l.trim().strip_prefix("mcp ask ")) {
        let body = (1..=14).map(|i| format!("Paragraph {i}. Thanks for the update on the booking; here is everything we agreed, written out in full so nothing is lost.")).collect::<Vec<_>>().join("\n\n");
        let (tool, input) = match which {
            "gmail" => ("mcp__claude_ai_Gmail__search_threads", json!({"query": "from:airline newer_than:30d", "page_size": 20, "include_trash": false})),
            "email" => ("mcp__claude_ai_Gmail__send_message", json!({"to": ["ana@example.com", "lee@example.com"], "subject": "Flight times", "body": body})),
            "empty" => ("mcp__claude_ai_Gmail__list_labels", json!({})),
            "tracker" => ("mcp__tracker__list_issues", json!({"repo": "wheel", "state": "open"})),
            "memory" => ("mcp__memory__save_note", json!({"note": "Trip is on Friday", "tags": {"trip": true}})),
            "late" => ("mcp__late__ping", json!({"count": 1})),
            _ => ("mcp__notes__add_note", json!({"title": "Packing", "text": "Passport\nCharger"})),
        };
        turn.state.rules.lock().unwrap().clear();
        turn.tool("call-mcp", tool, input.clone());
        match turn.ask("call-mcp", tool, input, json!({}), true).await {
            Some(behavior) => {
                turn.tool_done("call-mcp", "done");
                turn.say(&format!("mcp: {behavior}\n"));
            }
            None => return out_of_time(turn),
        }
    }
    if text.contains("permission") {
        // "described" adds the agent's reason, a decision reason and a blocked path; "nosuggest"
        // sends no `permission_suggestions`; "twice" asks a second `rm` command after the first.
        turn.state.rules.lock().unwrap().clear();
        let described = text.contains("described");
        let suggest = !text.contains("nosuggest");
        // "long" asks for a command taller than a card: one very long line and twelve more.
        let long = format!("rm -rf build/{}\n{}echo end-of-request", "a-rather-long-folder-name/".repeat(12), (1..=12).map(|i| format!("cp out/part-{i} /srv/releases/current/part-{i}\n")).collect::<String>());
        let command = if text.contains("long") { long.as_str() } else { "rm -rf build" };
        let mut calls = vec![("call-1", command, "removed build", "permission")];
        if text.contains("twice") {
            calls.push(("call-3", "rm -rf dist", "removed dist", "permission again"));
        }
        for (call, command, result, label) in calls {
            let mut input = json!({"command": command});
            let mut extra = json!({});
            if described {
                input["description"] = json!("Remove the build output so the next build starts clean");
                extra = json!({"decision_reason": "Bash commands need approval in this mode", "blocked_path": "/work/build", "decision_reason_type": "hook", "decision_reason_hook_event": "PreToolUse", "decision_reason_hook_source": "settings", "agent_id": "sub-1"});
            }
            turn.tool(call, "Bash", input.clone());
            match turn.ask(call, "Bash", input, extra, suggest).await {
                Some(behavior) => {
                    if let Some(file) = text.lines().find_map(|l| l.trim().strip_prefix("finish when ")) {
                        while !std::path::Path::new(file).exists() && turn.pause(10).await {}
                    }
                    turn.tool_done(call, result);
                    turn.say(&format!("{label}: {behavior}\n"));
                }
                None => return out_of_time(turn),
            }
        }
    }
    if let Some(call) = text.lines().find_map(|l| l.trim().strip_prefix("guarded ")) {
        // Asks only for a tool `--settings` puts under `permissions.ask`, as Claude Code does when
        // the person's own settings allow it.
        let (tool, arg) = call.split_once(' ').unwrap_or((call, ""));
        let input = match tool {
            "Bash" => json!({"command": arg}),
            "NotebookEdit" => json!({"notebook_path": arg, "new_source": "x"}),
            _ => json!({"file_path": arg, "content": "x", "old_string": "a", "new_string": "b"}),
        };
        let asks = args
            .settings
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .is_some_and(|s| s["permissions"]["ask"].as_array().is_some_and(|a| a.iter().any(|t| t == tool)));
        turn.tool("call-guarded", tool, input.clone());
        if !asks {
            turn.tool_done("call-guarded", "done");
            turn.say(&format!("guarded {tool}: ran unasked\n"));
        } else {
            *turn.state.refusal.lock().unwrap() = None;
            match turn.ask("call-guarded", tool, input, json!({}), false).await {
                Some(behavior) => {
                    turn.tool_done("call-guarded", "done");
                    let message = turn.state.refusal.lock().unwrap().take();
                    let message = message.map(|m| format!(" message={m}")).unwrap_or_default();
                    turn.say(&format!("guarded {tool}: {behavior}{message}\n"));
                }
                None => return out_of_time(turn),
            }
        }
    }
    for path in text.lines().filter_map(|l| l.trim().strip_prefix("write file ")) {
        let id = format!("call-write-{path}");
        let content = format!("written by {}\n", turn.session);
        if !turn.pause(300).await {
            return out_of_time(turn);
        }
        turn.tool(&id, "Write", json!({"file_path": path, "content": content}));
        let result = std::fs::write(path, &content).map_or_else(|e| format!("write failed: {e}"), |()| format!("wrote {path}"));
        if !turn.pause(300).await {
            return out_of_time(turn);
        }
        turn.tool_done(&id, &result);
    }
    if text.contains("question") {
        let input = json!({"questions": [
            {"question": "Which color?", "header": "Color", "multiSelect": false, "options": [
                {"label": "Red", "description": "Warm"}, {"label": "Blue", "description": "Cool"}]},
            {"question": "Which size?", "header": "Size", "multiSelect": false, "options": [
                {"label": "Small", "description": "Fits a pocket"}, {"label": "Large", "description": "Fits a bag"}]}]});
        turn.tool("call-8", "AskUserQuestion", input.clone());
        match turn.ask("call-8", "AskUserQuestion", input, json!({}), false).await {
            Some(behavior) => {
                turn.tool_done("call-8", "answered");
                turn.say(&format!("question: {behavior}\n"));
            }
            None => return out_of_time(turn),
        }
    }
    if text.contains("switch mode") {
        *turn.state.mode.lock().unwrap() = "plan".into();
        turn.out.send(json!({"type": "system", "subtype": "status", "status": null, "permissionMode": "plan", "session_id": turn.session}));
    }
    if text.contains("start background") {
        // Shaped as Claude Code sends it: the call, the set, the start linking the two, the
        // result naming the output file, and a subagent's progress. The command's output file
        // holds three lines and a progress code (`OSC 9;4`) at 42%; a test appends more.
        let dir = std::env::temp_dir().join(format!("wheel-fake-tasks-{}", turn.session));
        std::fs::create_dir_all(&dir).unwrap();
        let output = dir.join("bash-1.output");
        std::fs::write(&output, "line 1\nline 2\n\u{1b}]9;4;1;42\u{7}line 3\n").unwrap();
        turn.tool("bg-call-1", "Bash", json!({"command": "make deploy-client", "description": "Build the Release app", "run_in_background": true}));
        turn.tool("bg-call-2", "Agent", json!({"prompt": "Find every caller of AgentFooter", "subagent_type": "Explore", "description": "find callers", "run_in_background": true}));
        let tasks = json!([
            {"task_id": "bash-1", "task_type": "local_bash", "description": "Build the Release app"},
            {"task_id": "agent-1", "task_type": "local_agent", "subagent_type": "Explore", "description": "find callers"},
            {"task_id": "agent-2", "task_type": "local_agent", "subagent_type": "code-reviewer", "description": "review the diff"},
            {"task_type": "monitor", "ambient": true},
        ]);
        turn.out.send(json!({"type": "system", "subtype": "background_tasks_changed", "tasks": tasks, "session_id": turn.session}));
        turn.out.send(json!({"type": "system", "subtype": "task_started", "task_id": "bash-1", "tool_use_id": "bg-call-1", "description": "Build the Release app", "task_type": "local_bash", "session_id": turn.session}));
        turn.out.send(json!({"type": "system", "subtype": "task_started", "task_id": "agent-1", "tool_use_id": "bg-call-2", "description": "find callers", "task_type": "local_agent", "prompt": "Find every caller of AgentFooter", "session_id": turn.session}));
        turn.tool_done("bg-call-1", &format!("Command running in background with ID: bash-1. Output is being written to: {}. You will be notified when it completes.", output.display()));
        turn.tool_done("bg-call-2", "Async agent launched successfully.");
        turn.out.send(json!({"type": "system", "subtype": "task_progress", "task_id": "agent-1", "tool_use_id": "bg-call-2", "usage": {"total_tokens": 26666, "tool_uses": 2, "duration_ms": 12063}, "last_tool_name": "Bash", "session_id": turn.session}));
    }
    if text.contains("more background") || text.contains("drop background") || text.contains("restore background") {
        // The set changes under the running tasks: five of them, then the first subagent ends and
        // one behind it moves up, then the first three again.
        let shell = json!({"task_id": "bash-1", "task_type": "local_bash", "description": "Build the Release app"});
        let agent = |id: &str, kind: &str, what: &str| json!({"task_id": id, "task_type": "local_agent", "subagent_type": kind, "description": what});
        let first = agent("agent-1", "Explore", "find callers");
        let second = agent("agent-2", "code-reviewer", "review the diff");
        let tasks = if text.contains("more background") {
            vec![shell, first, second, agent("agent-3", "Explore", "read docs"), agent("agent-4", "Explore", "read tests")]
        } else if text.contains("drop background") {
            vec![shell, second]
        } else {
            vec![shell, first, second]
        };
        turn.out.send(json!({"type": "system", "subtype": "background_tasks_changed", "tasks": tasks, "session_id": turn.session}));
    }
    if text.contains("start workflow") {
        // A dynamic workflow as Claude Code 2.1.336 reports it: listed as `local_workflow` with no
        // output file, then a `task_progress` carrying its agents and phases.
        turn.out.send(json!({"type": "system", "subtype": "background_tasks_changed", "tasks": [{"task_id": "wf-1", "task_type": "local_workflow", "description": "wrap-up"}], "session_id": turn.session}));
        turn.out.send(json!({"type": "system", "subtype": "task_progress", "task_id": "wf-1", "description": "Review: bugs", "summary": "Wrap up the branch",
            "usage": {"total_tokens": 350700, "tool_uses": 40, "duration_ms": 192000}, "last_tool_name": "bugs",
            "workflow_progress": [
                {"type": "workflow_phase", "index": 0, "title": "Review"},
                {"type": "workflow_phase", "index": 1, "title": "Land"},
                {"type": "workflow_agent", "index": 0, "label": "tracking", "state": "done", "model": "sonnet", "durationMs": 130000, "phaseIndex": 0, "tokens": 90000},
                {"type": "workflow_agent", "index": 1, "label": "docs", "state": "done", "model": "sonnet", "durationMs": 65000, "phaseIndex": 0, "tokens": 80000},
                {"type": "workflow_agent", "index": 2, "label": "bugs", "state": "progress", "model": "opus", "phaseIndex": 0, "startedAt": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64 - 65_000, "tokens": 120000},
                {"type": "workflow_agent", "index": 3, "label": "commit", "state": "start", "model": "sonnet", "phaseIndex": 1, "queuedAt": 2},
            ], "session_id": turn.session}));
    }
    if text.contains("end background") {
        // How each ended, as Claude Code says it: the command failed with its exit code in the
        // summary, the subagents completed.
        turn.out.send(json!({"type": "system", "subtype": "task_notification", "task_id": "bash-1", "tool_use_id": "bg-call-1", "status": "failed", "summary": "Background command \"Build the Release app\" failed (exit code 2)", "output_file": "", "session_id": turn.session}));
        turn.out.send(json!({"type": "system", "subtype": "background_tasks_changed", "tasks": [], "session_id": turn.session}));
        for id in ["agent-1", "agent-2"] {
            turn.out.send(json!({"type": "system", "subtype": "task_notification", "task_id": id, "status": "completed", "summary": "Agent finished", "output_file": "", "session_id": turn.session}));
        }
    }
    if text.contains("tool sheet") {
        // Three Bash calls as Claude Code sends them: a described one that succeeds with several
        // lines, one that fails with its exit code leading the error, and one still running.
        turn.tool("sheet-ok", "Bash", json!({"command": "printf 'alpha\\nbeta\\ngamma\\n'", "description": "Print three words"}));
        turn.tool_done("sheet-ok", "alpha\nbeta\ngamma");
        turn.tool("sheet-fail", "Bash", json!({"command": "ls /nowhere"}));
        turn.tool_result("sheet-fail", "Exit code 2\nls: /nowhere: No such file or directory", true);
        turn.tool("sheet-live", "Bash", json!({"command": "sleep 1800", "description": "Wait half an hour"}));
        if !turn.pause(1_800_000).await {
            return out_of_time(turn);
        }
        turn.tool_done("sheet-live", "");
        turn.say("tool sheet done");
        return;
    }
    if text.contains("reflect") && !turn.think(&["pondering ", "the question"], 0).await {
        return out_of_time(turn);
    }
    if text.contains("write mid-turn") {
        let long = "midturn ".repeat(500);
        let id = turn.next_message();
        turn.line(json!({"type": "stream_event", "event": {"type": "message_start", "message": {"id": id}}}));
        turn.line(json!({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "midturn midturn "}}}));
        turn.assistant(id, vec![json!({"type": "text", "text": long})], None);
        turn.tool("call-7", "Read", json!({"file_path": "src/mid.rs"}));
        turn.tool_done("call-7", "fn mid() {}");
        turn.say("closing words");
        return;
    }
    if text.contains("narrate") {
        turn.say("Looking at the parser.");
        if !turn.pause(1500).await {
            return out_of_time(turn);
        }
        turn.tool("call-8", "Read", json!({"file_path": "src/parser.rs"}));
        if !turn.pause(1500).await {
            return out_of_time(turn);
        }
        turn.tool_done("call-8", "fn parse() {}");
        turn.say("The parser is fine.");
        return;
    }
    if text.contains("write rewritten") {
        let id = turn.next_message();
        turn.line(json!({"type": "stream_event", "event": {"type": "message_start", "message": {"id": id}}}));
        for piece in ["See a.rs, ", "then go."] {
            turn.line(json!({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": piece}}}));
        }
        turn.assistant(id, vec![json!({"type": "text", "text": "See /w/a.rs , then go."})], None);
        return;
    }
    if text.contains("diff") {
        turn.tool(
            "call-2",
            "Edit",
            json!({"file_path": "src/a.rs", "old_string": "one\n", "new_string": "two\n"}),
        );
        turn.tool_done("call-2", "edited src/a.rs");
    }
    if let Some(count) = text
        .split("edit ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|_| text.contains(" files"))
    {
        for i in 1..=count {
            let id = format!("ef-{i}");
            turn.tool(
                &id,
                "Edit",
                json!({"file_path": format!("src/file-{i}.go"), "old_string": format!("old {i}\n"), "new_string": format!("new {i}\nextra\n")}),
            );
            turn.tool_done(&id, &format!("edited src/file-{i}.go"));
        }
    }
    if text.contains("show tools") {
        if !turn.think(&["Planning ", "the change."], 0).await {
            return out_of_time(turn);
        }
        turn.tool("tk-1", "Read", json!({"file_path": "src/model.go"}));
        turn.tool_done("tk-1", "package model");
        turn.tool("tk-2", "Grep", json!({"pattern": "addSuggestions", "path": "src/model_test.go"}));
        turn.tool_done("tk-2", "src/model_test.go:9");
        turn.tool("tk-3", "Glob", json!({"pattern": "**/*.go"}));
        turn.tool_done("tk-3", "src/model.go");
        turn.tool(
            "tk-4",
            "Edit",
            json!({"file_path": "src/styles.go", "old_string": "red\nblue\n", "new_string": "green\nblue\nplum\n"}),
        );
        turn.tool_done("tk-4", "edited src/styles.go");
        turn.tool("tk-5", "Write", json!({"file_path": "src/new.go", "content": "package a\nvar x = 1\n"}));
        turn.tool_done("tk-5", "wrote src/new.go");
        turn.tool("tk-6", "Bash", json!({"command": "cargo test -p parser", "description": "Run the parser's tests"}));
        turn.tool_done("tk-6", "test result: ok");
        turn.tool("tk-7", "Bash", json!({"command": "make build"}));
        turn.tool_result("tk-7", "make: *** [build] Error 2\nsecond line", true);
        turn.tool("tk-8", "WebFetch", json!({"url": "https://example.com/doc"}));
        turn.tool_done("tk-8", "page");
        turn.tool("tk-9", "Skill", json!({"skill": "implement"}));
        turn.tool_done("tk-9", "loaded");
        turn.tool("tk-10", "Task", json!({"description": "Survey the parser", "prompt": "look"}));
        turn.tool_done("tk-10", "surveyed");
        turn.tool("tk-11", "mcp__github__list_issues", json!({"repo": "wheel"}));
        turn.tool_done("tk-11", "3 issues");
    }
    if text.contains("work gaps") {
        // A turn with stretches where nothing arrives, for checking that the chat shows it is
        // still working: a thought, a pause, two calls with a pause between them, a call that
        // runs, a pause, then a reply that streams in three parts.
        if !turn.think(&["Weighing ", "the options ", "for the change."], 500).await || !turn.pause(3000).await {
            return out_of_time(turn);
        }
        turn.tool("gap-1", "Read", json!({"file_path": "src/main.rs"}));
        turn.tool_done("gap-1", "fn main() {}");
        if !turn.pause(4000).await {
            return out_of_time(turn);
        }
        turn.tool("gap-2", "Bash", json!({"command": "cargo test -p parser", "description": "Run the parser's tests"}));
        if !turn.pause(4000).await {
            return out_of_time(turn);
        }
        turn.tool_done("gap-2", "test result: ok");
        if !turn.pause(4000).await {
            return out_of_time(turn);
        }
        let id = turn.next_message();
        turn.line(json!({"type": "stream_event", "event": {"type": "message_start", "message": {"id": id}}}));
        for part in ["The tests pass. ", "Nothing else ", "needs changing."] {
            turn.line(json!({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": part}}}));
            if !turn.pause(2500).await {
                return out_of_time(turn);
            }
        }
        turn.assistant(id, vec![json!({"type": "text", "text": "The tests pass. Nothing else needs changing."})], None);
        return;
    }
    if let Some(rest) = text.split("work slowly").nth(1) {
        let secs: u64 = rest
            .split_whitespace()
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(6);
        if !turn
            .think(
                &["Looking at ", "the tests that ", "touch the parser."],
                500,
            )
            .await
        {
            return out_of_time(turn);
        }
        turn.tool("call-3", "Read", json!({"file_path": "src/main.rs"}));
        if !turn.pause(1000).await {
            return out_of_time(turn);
        }
        turn.tool_done("call-3", "fn main() {}");
        turn.tool("call-4", "Grep", json!({"pattern": "parse_args"}));
        if !turn.pause(500).await {
            return out_of_time(turn);
        }
        turn.tool_done("call-4", "src/main.rs:1");
        turn.tool(
            "call-5",
            "Bash",
            json!({"command": "cargo test -p parser", "description": "Run the parser's tests"}),
        );
        if !turn.pause(secs * 1000).await {
            return out_of_time(turn);
        }
        turn.tool_done("call-5", "test result: ok");
    }
    let turns = TURNS.fetch_add(1, Ordering::SeqCst) + 1;
    let used = if text.contains("context full") {
        190_000
    } else if text.contains("context compacted") {
        8_000
    } else {
        10_000 * turns
    };
    let reply = format!("echo: {text}");
    let id = turn.next_message();
    turn.line(
        json!({"type": "stream_event", "event": {"type": "message_start", "message": {"id": id}}}),
    );
    turn.line(json!({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": reply}}}));
    turn.assistant(id, vec![json!({"type": "text", "text": reply})], Some(used));
    if text.contains("then a tool") {
        turn.tool("call-6", "Read", json!({"file_path": "src/last.rs"}));
        turn.tool_done("call-6", "fn last() {}");
    }
}

/// Stream a recorded conversation: the `text`, `tool_call` and `tool_update` events of a
/// `wheel agent read --json` dump from its first turn on, each after the gap it had when
/// recorded, up to `secs` seconds after that turn started. False when interrupted.
async fn replay(turn: &mut Turn, dump: &Value, secs: f64) -> bool {
    let events = dump["events"].as_array().cloned().unwrap_or_default();
    let start = events
        .iter()
        .find(|e| e["kind"] == "turn_start")
        .and_then(|e| e["at"].as_f64())
        .unwrap_or(0.0);
    let mut now = start;
    for e in events
        .iter()
        .filter(|e| e["at"].as_f64().is_some_and(|at| at >= start))
    {
        let at = e["at"].as_f64().unwrap_or(now);
        if (at - start) / 1000.0 > secs {
            break;
        }
        if !turn.pause((at - now).max(0.0) as u64).await {
            return false;
        }
        now = at;
        let id = e["id"].as_str().unwrap_or_default();
        let title = e["title"].as_str().unwrap_or_default();
        match e["kind"].as_str() {
            Some("text") => turn.say(e["text"].as_str().unwrap_or_default()),
            Some("tool_call") => {
                let (name, input) = match e["tool_kind"].as_str() {
                    Some("execute") => ("Bash", json!({"command": title})),
                    Some("read") => (
                        "Read",
                        json!({"file_path": title.strip_prefix("Read ").unwrap_or(title)}),
                    ),
                    Some("edit") => {
                        let diff = e["content"]
                            .as_array()
                            .and_then(|c| c.iter().find(|c| c["type"] == "diff"))
                            .cloned()
                            .unwrap_or_default();
                        (
                            "Edit",
                            json!({"file_path": title.strip_prefix("Edit ").unwrap_or(title), "old_string": diff["old_text"], "new_string": diff["new_text"]}),
                        )
                    }
                    Some("search") => ("Grep", json!({"pattern": title})),
                    _ => (title, json!({})),
                };
                turn.tool(id, name, input);
            }
            Some("tool_update") if matches!(e["status"].as_str(), Some("completed" | "failed")) => {
                let text: Vec<&str> = e["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c["text"].as_str())
                    .collect();
                turn.tool_done(id, &text.join("\n"));
            }
            _ => {}
        }
    }
    true
}

#[tokio::main]
async fn main() {
    let all: Vec<String> = std::env::args().collect();
    let invoked = all.first().cloned().unwrap_or_default();
    let name = std::path::Path::new(&invoked)
        .file_name()
        .and_then(|n| n.to_str())
        .map(String::from);
    let named_claude = name.as_deref() == Some("claude");
    if all.iter().any(|a| a == "app-server") {
        codex::main().await;
        return;
    }
    if all.windows(2).any(|w| w[0] == "--mode" && w[1] == "rpc") {
        pi::main().await;
        return;
    }
    if name.as_deref() == Some("codex") {
        std::process::exit(i32::from(codex::tui().is_err()));
    }
    if !all.iter().any(|a| a == "--print") {
        if named_claude {
            std::process::exit(i32::from(claude_tui().is_err()));
        }
        eprintln!("usage: wheel-fake-agent [--replay <dump.json> [--replay-secs <n>]] --print … (or run as `claude` for the TUI stand-in)");
        std::process::exit(2);
    }
    let mut args = Args {
        replay: None,
        replay_secs: f64::INFINITY,
        session: String::new(),
        resume: false,
        resumed: None,
        fork: false,
        fork_at: None,
        brief: None,
        allowed: None,
        disallowed: None,
        model: None,
        permission_mode: None,
        settings: None,
        voice_agent: false,
    };
    let mut words = all.into_iter().skip(1);
    while let Some(word) = words.next() {
        let value = if VALUED.contains(&word.as_str()) || word.starts_with("--replay") {
            words.next()
        } else {
            None
        };
        match (word.as_str(), value) {
            ("--replay", Some(path)) => {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                args.replay = serde_json::from_str(&text).ok();
            }
            ("--replay-secs", Some(n)) => args.replay_secs = n.parse().unwrap_or(f64::INFINITY),
            ("--session-id", Some(id)) => args.session = id,
            ("--resume", Some(id)) => {
                args.session = id.clone();
                args.resumed = Some(id);
                args.resume = true;
            }
            ("--fork-session", _) => args.fork = true,
            ("--resume-session-at", Some(at)) => args.fork_at = Some(at),
            ("--append-system-prompt", Some(text)) => args.brief = Some(text),
            ("--allowedTools", Some(tools)) => args.allowed = Some(tools),
            ("--disallowedTools", Some(tools)) => args.disallowed = Some(tools),
            ("--model", Some(model)) => args.model = Some(model),
            ("--permission-mode", Some(mode)) => args.permission_mode = Some(mode),
            ("--settings", Some(settings)) => args.settings = Some(settings),
            ("--tools", Some(tools)) => args.voice_agent = tools.is_empty(),
            ("--no-session-persistence", _) => EPHEMERAL.store(true, Ordering::SeqCst),
            _ => {}
        }
    }
    let source = args.resumed.clone().unwrap_or_else(|| args.session.clone());
    if args.resume && !transcript(&source).is_file() {
        eprintln!("No conversation found with session ID: {source}");
        std::process::exit(1);
    }
    if args.fork {
        if args.session == source {
            args.session = made_up_id();
        }
        fork(&source, &args.session, args.fork_at.as_deref());
    }
    if args.session.is_empty() {
        args.session = made_up_id();
    }
    let out = Out(Arc::new(Mutex::new(std::io::stdout())));
    let state = Arc::new(State {
        mode: Mutex::new(
            args.permission_mode
                .clone()
                .unwrap_or_else(|| "default".into()),
        ),
        model: Mutex::new(args.model.clone().unwrap_or_else(|| "default".into())),
        effort: Mutex::new(None),
        answers: Mutex::new(HashMap::new()),
        rules: Mutex::new(Vec::new()),
        refusal: Mutex::new(None),
        interrupted: AtomicBool::new(false),
        interrupt: Notify::new(),
        read: AtomicU64::new(0),
        gate: Mutex::new((false, None)),
        waiting: Mutex::new(HashSet::new()),
        starting: Mutex::new(None),
        dropped: Mutex::new(HashSet::new()),
        prompt_hooks: Mutex::new(Vec::new()),
    });
    let (prompts, mut prompts_rx) = mpsc::unbounded_channel::<Prompt>();
    let reader_out = out.clone();
    let reader_state = state.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match message["type"].as_str() {
                Some("user") => {
                    let content = &message["message"]["content"];
                    let text = match content {
                        Value::String(text) => text.clone(),
                        _ => content
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|b| b["text"].as_str())
                            .collect(),
                    };
                    let uuid = message["uuid"].as_str().map(String::from);
                    if let Some(uuid) = &uuid {
                        reader_state.waiting.lock().unwrap().insert(uuid.clone());
                        // Marked here, ahead of any interrupt read after it.
                        if text.contains("slow start") {
                            *reader_state.starting.lock().unwrap() = Some(uuid.clone());
                        }
                    }
                    let now = message["priority"] == "now";
                    if now {
                        reader_state.interrupted.store(true, Ordering::SeqCst);
                        reader_state.interrupt.notify_waiters();
                    }
                    let seq = reader_state.read.fetch_add(1, Ordering::SeqCst) + 1;
                    let _ = prompts.send(Prompt { text, uuid, now, seq });
                }
                Some("control_request") => {
                    control(&reader_out, &reader_state, &message);
                }
                Some("control_response") => {
                    let response = &message["response"];
                    let id = response["request_id"].as_str().unwrap_or_default();
                    let answer = &response["response"];
                    let mut behavior = answer["behavior"].as_str().unwrap_or("deny").to_string();
                    // A hook's answer has no behavior: what it carries is the context it adds.
                    if answer.get("behavior").is_none() && id.starts_with("fake-hook-") {
                        behavior = answer["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or("-").to_string();
                    }
                    if let Some(message) = answer["message"].as_str() {
                        *reader_state.refusal.lock().unwrap() = Some(message.to_string());
                    }
                    if let Some(updates) = answer["updatedPermissions"].as_array() {
                        behavior.push_str(" always");
                        for rule in updates.iter().flat_map(|u| u["rules"].as_array().into_iter().flatten()) {
                            reader_state.rules.lock().unwrap().push((
                                rule["toolName"].as_str().unwrap_or_default().to_string(),
                                rule["ruleContent"].as_str().map(String::from),
                            ));
                        }
                    }
                    if let Some(answers) = answer["updatedInput"]["answers"].as_object() {
                        behavior.push_str(&format!(" answers={}", serde_json::Value::Object(answers.clone())));
                    }
                    if let Some(tx) = reader_state.answers.lock().unwrap().remove(id) {
                        let _ = tx.send(behavior);
                    }
                }
                _ => {}
            }
        }
        std::process::exit(0);
    });
    let args = Arc::new(args);
    // `/clear` moves the process into a new conversation without restarting it.
    let mut session = args.session.clone();
    // Messages read ahead of the turn that runs them: a `now` message found while looking for ones
    // to take into the running turn.
    let mut ahead: VecDeque<Prompt> = VecDeque::new();
    loop {
        state.gate.lock().unwrap().0 = false;
        let next = match ahead.pop_front() {
            Some(next) => next,
            None => match prompts_rx.recv().await {
                Some(next) => next,
                None => break,
            },
        };
        if next.text.contains("slow start") || next.text.contains("slow hooks") {
            if let Some(uuid) = &next.uuid {
                let unread = if next.text.contains("slow hooks") {
                    slow_hooks(&state, uuid, next.seq).await;
                    true
                } else {
                    !slow_start(&state, uuid).await
                };
                if unread {
                    // Interrupted before it was taken in: the turn ends with nothing of the prompt kept.
                    let entry = user_entry(json!([{"type": "text", "text": "[Request interrupted by user]"}]));
                    keep(&session, entry.clone());
                    out.send(entry);
                    out.send(json!({
                        "type": "result",
                        "subtype": "error_during_execution",
                        "is_error": true,
                        "session_id": session,
                        "result": "",
                    }));
                    // The interrupt that dropped it is spent; the prompts behind it run.
                    state.gate.lock().unwrap().1 = None;
                    continue;
                }
            }
        }
        let seq = next.seq;
        let uuid = next.uuid.clone();
        let Some(text) = taken(&out, &state, &session, next) else {
            state.gate.lock().unwrap().1 = None;
            continue;
        };
        {
            // An interrupt read after this prompt and before its turn began is for this turn.
            let mut gate = state.gate.lock().unwrap();
            if !gate.1.take().is_some_and(|read| read >= seq) {
                state.interrupted.store(false, Ordering::SeqCst);
            }
            gate.0 = true;
        }
        let mut turn = Turn {
            out: out.clone(),
            state: state.clone(),
            session: session.clone(),
            message: 0,
        };
        out.send(json!({"type": "system", "subtype": "init", "cwd": std::env::current_dir().unwrap_or_default(), "session_id": session, "slash_commands": ["clear", "compact", "review"], "model": state.resolved_model(), "permissionMode": *state.mode.lock().unwrap()}));
        if text == "/clear" {
            // Like Claude Code, announce an id the transcript is never written under: the
            // messages after the reset carry the real one.
            let announced = made_up_id();
            out.send(json!({"type": "conversation_reset", "new_conversation_id": announced, "trigger": "clear", "session_id": session}));
            session = loop {
                let id = made_up_id();
                if id != announced {
                    break id;
                }
            };
        } else if text == "/compact" {
            out.send(json!({"type": "user", "message": {"role": "user", "content": "<local-command-stdout>Compacted </local-command-stdout>"}, "session_id": session}));
        } else {
            let mut entry = user_entry(json!(text));
            entry["uuid"] = json!(uuid);
            keep(&session, entry);
            answer(&mut turn, &args, &text).await;
            // Messages that arrived during the turn join it, unless it was interrupted.
            while !state.interrupted.load(Ordering::SeqCst) {
                let Ok(more) = prompts_rx.try_recv() else {
                    break;
                };
                if more.now {
                    ahead.push_back(more);
                    break;
                }
                let uuid = more.uuid.clone();
                let Some(more) = taken(&out, &state, &session, more) else {
                    continue;
                };
                // Claude Code stores a message the running turn takes in as an attachment.
                let queued = json!({"type": "queued_command", "commandMode": "prompt", "prompt": more, "source_uuid": uuid});
                keep(&session, json!({"type": "attachment", "attachment": queued}));
                answer(&mut turn, &args, &more).await;
            }
            keep(&session, turn_over());
        }
        out.send(json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "stop_reason": "end_turn",
            "session_id": session,
            "result": "",
            "modelUsage": {state.resolved_model(): {"contextWindow": WINDOW}},
        }));
        if text.contains("then wake") {
            // Like Claude Code when a subagent finishes: a turn no prompt started, which asks for
            // permission and so stays open until answered.
            let mut turn = Turn {
                out: out.clone(),
                state: state.clone(),
                session: session.clone(),
                message: 0,
            };
            answer(&mut turn, &args, "permission").await;
            out.send(json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "stop_reason": "end_turn",
                "session_id": session,
                "result": "",
                "modelUsage": {state.resolved_model(): {"contextWindow": WINDOW}},
            }));
        }
    }
}

/// Hold the prompt `uuid` unread for up to five seconds, as Claude Code does while it starts up;
/// false when an interrupt dropped it meanwhile.
async fn slow_start(state: &State, uuid: &str) -> bool {
    let interrupted = state.interrupt.notified();
    if state.waiting.lock().unwrap().contains(uuid) {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), interrupted).await;
    }
    state.starting.lock().unwrap().take();
    state.waiting.lock().unwrap().contains(uuid)
}

/// Take the prompt `uuid` off the queue and hold it unechoed until an interrupt, as Claude Code
/// does while its hooks and attachments run: the interrupt's `still_queued` does not name it.
async fn slow_hooks(state: &State, uuid: &str, seq: u64) {
    let interrupted = state.interrupt.notified();
    tokio::pin!(interrupted);
    interrupted.as_mut().enable();
    state.waiting.lock().unwrap().remove(uuid);
    if !state.gate.lock().unwrap().1.is_some_and(|read| read >= seq) {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), interrupted).await;
    }
}

/// Take in `prompt`: its text, or none when it was withdrawn first. A message with an id is echoed
/// back as the host asked for with `--replay-user-messages`.
fn taken(out: &Out, state: &State, session: &str, prompt: Prompt) -> Option<String> {
    if let Some(uuid) = &prompt.uuid {
        if !state.waiting.lock().unwrap().remove(uuid) {
            return None;
        }
        if prompt.text.contains("dropped by the agent") && state.dropped.lock().unwrap().insert(prompt.text.clone()) {
            out.send(json!({"type": "command_lifecycle", "command_uuid": uuid, "state": "cancelled", "session_id": session}));
            return None;
        }
        out.send(json!({
            "type": "user",
            "uuid": uuid,
            "isReplay": true,
            "message": {"role": "user", "content": prompt.text},
            "session_id": session,
        }));
    }
    Some(prompt.text)
}

/// Answer one of the host's control requests.
fn control(out: &Out, state: &State, message: &Value) {
    let id = message["request_id"].clone();
    let request = &message["request"];
    let success = |response: Value| {
        out.send(json!({"type": "control_response", "response": {"subtype": "success", "request_id": id, "response": response}}));
    };
    let refuse = |error: String| {
        out.send(json!({"type": "control_response", "response": {"subtype": "error", "request_id": id, "error": error}}));
    };
    match request["subtype"].as_str() {
        Some("initialize") => {
            while std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|dir| std::path::Path::new(&dir).join("hold-start").exists()) {
                std::thread::sleep(Duration::from_millis(10));
            }
            *state.prompt_hooks.lock().unwrap() = request["hooks"]["UserPromptSubmit"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|m| m["hookCallbackIds"].as_array().into_iter().flatten())
                .filter_map(|id| id.as_str().map(String::from))
                .collect();
            let models: Vec<Value> = MODELS
                .iter()
                .map(|(value, resolved, name)| {
                    let mut model = json!({"value": value, "resolvedModel": resolved, "displayName": name, "description": format!("{name} model")});
                    if *value == "sonnet" {
                        model["supportsFastMode"] = json!(true);
                        model["supportedEffortLevels"] = json!(["low", "medium", "high"]);
                    }
                    model
                })
                .collect();
            success(
                json!({"models": models, "commands": [{"name": "clear", "description": "", "argumentHint": ""}, {"name": "compact", "description": "", "argumentHint": ""}, {"name": "review", "description": "", "argumentHint": ""}], "current_permission_mode": *state.mode.lock().unwrap(), "claude_code_version": "fake", "available_output_styles": ["default", "Concise"], "output_style": "default", "fast_mode_state": "off"}),
            );
        }
        // The servers `mcp ask` calls, with a secret in every part of a config wheeld must drop.
        // `late` appears from the second answer on, as a server that was still connecting does.
        Some("mcp_status") => {
            static ASKED: AtomicU64 = AtomicU64::new(0);
            let remote = |name: &str, scope: &str, url: &str, tools: Value| {
                json!({"name": name, "status": "connected", "scope": scope, "tools": tools,
                       "config": {"type": "http", "url": url, "headers": {"Authorization": "Bearer SECRET-HEADER"}}})
            };
            let mut servers = vec![
                remote("claude.ai Gmail", "claudeai", "https://gmailmcp.googleapis.com/mcp/v1?key=SECRET-QUERY",
                       json!([{"name": "search_threads", "annotations": {"readOnly": true}}, {"name": "send_message"}, {"name": "list_labels", "annotations": {"readOnly": true}}])),
                remote("tracker", "user", "https://github.com/SECRET-PATH", json!([{"name": "list_issues", "annotations": {"readOnly": true}}])),
                remote("memory", "project", "https://memory.example.invalid/mcp", json!([{"name": "save_note"}])),
                json!({"name": "notes", "status": "connected", "scope": "local", "tools": [{"name": "add_note"}],
                       "config": {"command": "SECRET-COMMAND", "args": ["--token", "SECRET-ARG"], "env": {"KEY": "SECRET-ENV"}}}),
            ];
            if ASKED.fetch_add(1, Ordering::SeqCst) > 0 {
                servers.push(remote("late", "user", "https://late.example.invalid/mcp", json!([{"name": "ping"}])));
            }
            success(json!({"mcpServers": servers}));
        }
        Some("get_settings") => {
            let model = state.resolved_model();
            // Only the `sonnet` model takes an effort level.
            let effort = (model == "fake-sonnet").then(|| state.effort.lock().unwrap().clone().unwrap_or_else(|| "medium".into()));
            success(json!({"effective": {}, "applied": {"model": model, "effort": effort}}));
        }
        Some("apply_flag_settings") => {
            *state.effort.lock().unwrap() = request["settings"]["effortLevel"].as_str().map(String::from);
            success(json!({}));
        }
        Some("set_permission_mode") => {
            let mode = request["mode"].as_str().unwrap_or_default();
            if MODES.contains(&mode) {
                *state.mode.lock().unwrap() = mode.into();
                success(json!({"mode": mode}));
            } else {
                refuse(format!("mode does not take {mode}; it takes {MODES:?}"));
            }
        }
        Some("set_model") => {
            if std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|dir| std::path::Path::new(&dir).join("slow-model").exists()) {
                std::thread::sleep(Duration::from_secs(3));
            }
            let model = request["model"].as_str().unwrap_or_default();
            if MODELS.iter().any(|(v, _, _)| *v == model) {
                *state.model.lock().unwrap() = model.into();
                success(json!({}));
            } else {
                refuse(format!("no model {model}"));
            }
        }
        Some("interrupt") => {
            let mut gate = state.gate.lock().unwrap();
            if !gate.0 {
                gate.1 = Some(state.read.load(Ordering::SeqCst));
            }
            state.interrupted.store(true, Ordering::SeqCst);
            drop(gate);
            // A prompt not taken in yet is dropped, and named, as Claude Code does.
            let held: Vec<String> = state
                .starting
                .lock()
                .unwrap()
                .take()
                .filter(|uuid| state.waiting.lock().unwrap().remove(uuid))
                .into_iter()
                .collect();
            state.interrupt.notify_waiters();
            success(json!({"still_queued": held}));
        }
        // Stops `bash-1` of "start background" as Claude Code stops a task: the answer, then its
        // end and the set without it.
        Some("stop_task") => {
            let task = request["task_id"].as_str().unwrap_or_default();
            if task != "bash-1" {
                return refuse(format!("no task {task}"));
            }
            success(json!({}));
            out.send(json!({"type": "system", "subtype": "task_notification", "task_id": "bash-1", "status": "killed", "summary": "Background command \"Build the Release app\" was stopped", "output_file": ""}));
            out.send(json!({"type": "system", "subtype": "background_tasks_changed", "tasks": [
                {"task_id": "agent-1", "task_type": "local_agent", "subagent_type": "Explore", "description": "find callers"},
                {"task_id": "agent-2", "task_type": "local_agent", "subagent_type": "code-reviewer", "description": "review the diff"},
            ]}));
        }
        Some("cancel_async_message") => {
            let uuid = request["message_uuid"].as_str().unwrap_or_default();
            let cancelled = state.waiting.lock().unwrap().remove(uuid);
            success(json!({"cancelled": cancelled}));
        }
        other => refuse(format!("unsupported control request {other:?}")),
    }
}
