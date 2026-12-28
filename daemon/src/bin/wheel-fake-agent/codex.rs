//! The Codex stand-in: `wheel-fake-agent app-server` speaks the JSON-RPC `codex app-server` does,
//! one object per line. It answers `initialize`, opens a thread on `thread/start` (the id is made
//! up) and reopens one on `thread/resume`, keeping each thread as Codex does: a rollout at
//! `$CODEX_HOME/sessions/2026/01/01/rollout-<time>-<id>.jsonl` (`~/.codex` when the variable is
//! unset), whose first line names the thread's id and directory and which holds a `task_started`
//! event when a turn begins, `user_message` and `agent_message` events for what was said, and a
//! `task_complete` (or `turn_aborted`) event when it ends. Resuming an id with no rollout is an
//! error, as Codex's is. `turn/interrupt` stops the running turn, which discards what was steered into it unread.
//! `model/list` offers `fake-codex`, the hidden `fake-codex-mini` and `gpt-6.1-terra` (left out
//! when started with `--no-terra`); `thread/start` answers with the `model` it was given,
//! `fake-codex` without one.
//!
//! An ephemeral `thread/start` with `developerInstructions` is a voice agent's thread, refused
//! unless it is read-only and never asks. Each of its turns answers `Voice says: <the prompt's
//! second line>.`, after 3 s when the prompt contains "slow voice", and keeps no rollout.
//!
//! Each `turn/start` prompt gets the reply `echo: <prompt>`, streamed as `agentMessage` deltas,
//! then `thread/tokenUsage/updated` reporting 10,000 tokens per turn the thread has had in a
//! 200,000-token window. Before the echo, a prompt containing:
//! - "show setup" reports `setup: codex_home=<CODEX_HOME> thread=<id> policy=<approvalPolicy of
//!   the turn>`, `brief: <the first line of developerInstructions>` (`-` when unset or none) and
//!   `sandbox: <sandbox of thread/start>` (`-` when unset);
//! - "permission" runs `rm -rf build` as item "call-1", asks `item/commandExecution/requestApproval`
//!   with the reason "Remove the build output", offering `accept`, `acceptForSession` and `cancel`, and reports `permission: <decision>`;
//! - "edit" changes `src/a.rs` as item "call-2", asks `item/fileChange/requestApproval` and
//!   reports `edit: <decision>`;
//! - "reflect" streams the reasoning summary `pondering ` and `the question`;
//! - "two line command" starts a command written over two lines as item "call-3" and leaves it
//!   running;
//! - "work slowly" works for 30 s unless interrupted;
//! - "think then hold" streams the thought `thinking` at once, then holds for 10 s unless
//!   interrupted;
//! - "hold first N" stays silent for N ms (3000 when no number follows) unless interrupted;
//! - "hold until PATH" stays silent until the file PATH exists, unless interrupted;
//! - "die now" exits with status 3 mid-turn.
//!
//! Run under the name `codex` (`codex [resume <id>]`) it is a stand-in for the Codex TUI in a
//! terminal, over the same rollouts: it prints each kept turn as `> <prompt>` and its reply, then
//! `codex-fake <id> ready`, then answers each line read with `echo: <line>` and keeps the turn,
//! until `/exit` or the end of its input. A line containing "work slowly" takes 3 s, with the
//! rollout showing the turn open meanwhile.

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{oneshot, Notify};

const WINDOW: u64 = 200_000;

#[derive(Clone)]
struct Out(Arc<Mutex<std::io::Stdout>>);

impl Out {
    fn send(&self, line: Value) {
        let mut stdout = self.0.lock().unwrap();
        let _ = writeln!(stdout, "{line}");
        let _ = stdout.flush();
    }

    fn notify(&self, method: &str, params: Value) {
        self.send(json!({"method": method, "params": params}));
    }
}

struct State {
    out: Out,
    thread: Mutex<String>,
    cwd: Mutex<String>,
    brief: Mutex<Option<String>>,
    sandbox: Mutex<Option<String>>,
    permissions: Mutex<Value>,
    turns: AtomicU64,
    next_server_request: AtomicU64,
    answers: Mutex<HashMap<u64, oneshot::Sender<String>>>,
    interrupted: AtomicBool,
    interrupt: Notify,
    /// The turn running, for `turn/steer` to name.
    current: Mutex<Option<String>>,
    /// The thread is a voice agent's.
    voice: AtomicBool,
    /// Messages sent with `turn/steer` that the turn has not taken in, with the id each was sent
    /// under.
    steered: Mutex<Vec<(String, String)>>,
    /// The last turn's `additionalContext`.
    context: Mutex<Value>,
    /// The running turn's `clientUserMessageId`.
    client_id: Mutex<Value>,
}

fn home() -> PathBuf {
    std::env::var("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            // A no-override test must not read config or write fake rollouts in the person's
            // real Codex home. Keep the fake default under this fixture daemon's support dir.
            std::env::var_os("WHEEL_TOKEN_FILE")
                .and_then(|file| PathBuf::from(file).parent().map(|p| p.join("fake-codex-default")))
                .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".codex"))
        })
}

/// Thread `id`'s rollout, wherever under `sessions` it was filed.
fn rollout(id: &str) -> Option<PathBuf> {
    fn find(dir: &std::path::Path, suffix: &str) -> Option<PathBuf> {
        for entry in std::fs::read_dir(dir).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(found) = find(&path, suffix) {
                    return Some(found);
                }
            } else if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(suffix))
            {
                return Some(path);
            }
        }
        None
    }
    find(&home().join("sessions"), &format!("-{id}.jsonl"))
}

/// Append `payload` as an event to thread `id`'s rollout, creating it, with the first line that
/// names the thread and `cwd`, when it is the first.
fn event(id: &str, cwd: &str, payload: Value) {
    let path = rollout(id).unwrap_or_else(|| {
        let dir = home().join("sessions/2026/01/01");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("rollout-2026-01-01T00-00-00-{id}.jsonl"));
        let meta = json!({"type": "session_meta", "payload": {"id": id, "cwd": cwd}});
        let _ = std::fs::write(&path, format!("{meta}\n"));
        path
    });
    if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(path) {
        crate::append_line(&mut file, &json!({"type": "event_msg", "payload": payload}));
    }
}

/// A turn begins.
fn task_started(id: &str, cwd: &str) {
    event(id, cwd, json!({"type": "task_started"}));
}

/// A turn that answered: what was said, then the turn's end.
fn task_complete(id: &str, cwd: &str, messages: &[(Value, &str)], reply: &str) {
    for (client_id, message) in messages {
        event(id, cwd, json!({"type": "user_message", "message": message, "client_id": client_id}));
    }
    event(id, cwd, json!({"type": "agent_message", "message": reply}));
    event(id, cwd, json!({"type": "task_complete"}));
}

/// The thread's kept turns, as `thread/resume` reports them.
fn turns(id: &str) -> Option<Vec<Value>> {
    let text = std::fs::read_to_string(rollout(id)?).ok()?;
    let mut said = Vec::new();
    let mut turns = Vec::new();
    for entry in text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let payload = &entry["payload"];
        match (entry["type"].as_str(), payload["type"].as_str()) {
            (Some("event_msg"), Some("user_message")) => {
                let n = said.len();
                said.push(json!({"type": "userMessage", "id": format!("u{}-{n}", turns.len()), "clientId": payload["client_id"], "content": [{"type": "text", "text": payload["message"]}]}));
            }
            (Some("event_msg"), Some("agent_message")) => {
                let n = turns.len();
                let mut items = std::mem::take(&mut said);
                items.push(json!({"type": "agentMessage", "id": format!("m{n}"), "text": payload["message"], "phase": "final_answer"}));
                turns.push(json!({"id": format!("turn-{n}"), "status": "completed", "items": items}));
            }
            _ => {}
        }
    }
    Some(turns)
}

/// The latest thread settings, mirroring Codex's persisted reviewer on resume.
fn saved_permissions(thread: &str) -> Option<Value> {
    let text = std::fs::read_to_string(rollout(thread)?).ok()?;
    text.lines().rev().filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find_map(|entry| (entry["payload"]["type"] == "permissions")
            .then(|| entry["payload"]["settings"].clone()))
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

/// Deliberately non-default fields catch lossy host reconstruction of the resolved policy.
fn resolved_permissions(params: &Value) -> Value {
    let config: Value = std::fs::read_to_string(home().join("config.toml")).ok()
        .and_then(|text| toml::from_str::<toml::Value>(&text).ok())
        .and_then(|config| serde_json::to_value(config).ok()).unwrap_or(Value::Null);
    let sandbox = match params["sandbox"].as_str().or(config["sandbox_mode"].as_str()).unwrap_or("workspace-write") {
        "read-only" => json!({"type": "readOnly", "networkAccess": false}),
        "danger-full-access" => json!({"type": "dangerFullAccess"}),
        _ => json!({"type": "workspaceWrite", "networkAccess": true,
            "writableRoots": ["/tmp/wheel-extra-root"], "excludeTmpdirEnvVar": true,
            "excludeSlashTmp": true}),
    };
    let policy = if config["fake_derived_untrusted"] == true { json!("untrusted") }
        else { params.get("approvalPolicy").or(config.get("approval_policy")).cloned().unwrap_or(json!("on-request")) };
    json!({"approvalPolicy": policy,
        "approvalsReviewer": params.get("approvalsReviewer").or(config.get("approvals_reviewer")).cloned().unwrap_or(json!("auto_review")),
        "activePermissionProfile": params.get("permissions").or(config.get("default_permissions")).map(|id| json!({"id": id})),
        "sandbox": sandbox})
}

pub async fn main() {
    let out = Out(Arc::new(Mutex::new(std::io::stdout())));
    let state = Arc::new(State {
        out: out.clone(),
        thread: Mutex::new(String::new()),
        cwd: Mutex::new(String::new()),
        brief: Mutex::new(None),
        sandbox: Mutex::new(None),
        permissions: Mutex::new(Value::Null),
        turns: AtomicU64::new(0),
        next_server_request: AtomicU64::new(100),
        answers: Mutex::new(HashMap::new()),
        interrupted: AtomicBool::new(false),
        interrupt: Notify::new(),
        current: Mutex::new(None),
        voice: AtomicBool::new(false),
        steered: Mutex::new(Vec::new()),
        context: Mutex::new(Value::Null),
        client_id: Mutex::new(Value::Null),
    });
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let id = message["id"].clone();
        let params = &message["params"];
        match message["method"].as_str() {
            Some("initialize") => out.send(json!({"id": id, "result": {
                "userAgent": "wheel-fake-codex/0",
                "codexHome": home().display().to_string(),
                "platformFamily": "unix",
                "platformOs": "macos",
            }})),
            Some("model/list") => {
                let mut models = vec![
                    json!({"id": "fake-codex", "model": "fake-codex", "hidden": false}),
                    json!({"id": "fake-codex-mini", "model": "fake-codex-mini", "hidden": true}),
                ];
                if !std::env::args().any(|a| a == "--no-terra") {
                    models.push(json!({"id": "gpt-6.1-terra", "model": "gpt-6.1-terra", "hidden": false}));
                }
                out.send(json!({"id": id, "result": {"data": models}}));
            }
            Some("thread/start") => {
                let thread = made_up_id();
                let permissions = resolved_permissions(params);
                let voice = params["ephemeral"] == true && params["developerInstructions"].is_string();
                if voice && (params["sandbox"] != "read-only" || params["approvalPolicy"] != "never") {
                    out.send(json!({"id": id, "error": {"code": -32600, "message": "a voice thread must be read-only and never ask"}}));
                    continue;
                }
                state.voice.store(voice, Ordering::SeqCst);
                if params["ephemeral"] == true && !voice {
                    let mut result = permissions;
                    result["thread"] = json!({"id": thread, "turns": []});
                    out.send(json!({"id": id, "result": result}));
                    continue;
                }
                *state.permissions.lock().unwrap() = permissions.clone();
                *state.thread.lock().unwrap() = thread.clone();
                *state.cwd.lock().unwrap() = params["cwd"].as_str().unwrap_or_default().into();
                *state.brief.lock().unwrap() =
                    params["developerInstructions"].as_str().map(String::from);
                *state.sandbox.lock().unwrap() = params["sandbox"].as_str().map(String::from);
                out.send(json!({"id": id, "result": {
                    "thread": {"id": thread, "turns": []},
                    "model": params["model"].as_str().unwrap_or("fake-codex"),
                    "approvalPolicy": permissions["approvalPolicy"],
                    "approvalsReviewer": permissions["approvalsReviewer"],
                    "sandbox": permissions["sandbox"],
                    "activePermissionProfile": permissions["activePermissionProfile"],
                }}));
            }
            Some("thread/resume") => {
                let thread = params["threadId"].as_str().unwrap_or_default().to_string();
                match turns(&thread) {
                    None => out.send(json!({"id": id, "error": {
                        "code": -32600,
                        "message": format!("no rollout found for thread id {thread}"),
                    }})),
                    Some(turns) => {
                        let mut permissions = saved_permissions(&thread).unwrap_or_else(|| resolved_permissions(params));
                        for key in ["approvalPolicy", "approvalsReviewer"] {
                            if let Some(value) = params.get(key) { permissions[key] = value.clone(); }
                        }
                        if params.get("sandbox").is_some() || params.get("permissions").is_some() {
                            let resolved = resolved_permissions(params);
                            permissions["sandbox"] = resolved["sandbox"].clone();
                            permissions["activePermissionProfile"] = resolved["activePermissionProfile"].clone();
                        }
                        *state.permissions.lock().unwrap() = permissions.clone();
                        *state.thread.lock().unwrap() = thread.clone();
                        *state.cwd.lock().unwrap() =
                            params["cwd"].as_str().unwrap_or_default().into();
                        state.turns.store(turns.len() as u64, Ordering::SeqCst);
                        *state.brief.lock().unwrap() =
                            params["developerInstructions"].as_str().map(String::from);
                        out.send(json!({"id": id, "result": {
                            "thread": {"id": thread, "turns": turns},
                            "model": "fake-codex",
                            "approvalPolicy": permissions["approvalPolicy"],
                            "approvalsReviewer": permissions["approvalsReviewer"],
                            "sandbox": permissions["sandbox"],
                            "activePermissionProfile": permissions["activePermissionProfile"],
                        }}));
                    }
                }
            }
            Some("turn/start") => {
                state.interrupted.store(false, Ordering::SeqCst);
                let turn = format!("turn-{}", state.turns.load(Ordering::SeqCst));
                out.send(json!({"id": id, "result": {"turn": {"id": turn, "status": "inProgress", "items": []}}}));
                *state.context.lock().unwrap() = params["additionalContext"].clone();
                *state.client_id.lock().unwrap() = params["clientUserMessageId"].clone();
                let prompt: String = params["input"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c["text"].as_str())
                    .collect();
                let mut permissions = state.permissions.lock().unwrap();
                for key in ["approvalPolicy", "approvalsReviewer"] {
                    if let Some(value) = params.get(key) { permissions[key] = value.clone(); }
                }
                if let Some(sandbox) = params.get("sandboxPolicy") { permissions["sandbox"] = sandbox.clone(); }
                let policy = permissions["approvalPolicy"].as_str().unwrap_or("-").to_string();
                drop(permissions);
                let state = state.clone();
                if state.voice.load(Ordering::SeqCst) {
                    tokio::spawn(async move { voice_turn(state, turn, prompt).await });
                } else {
                    tokio::spawn(async move { run_turn(state, turn, prompt, policy).await });
                }
            }
            Some("thread/settings/update") => {
                let mut permissions = state.permissions.lock().unwrap();
                if let Some(policy) = params.get("approvalPolicy") {
                    permissions["approvalPolicy"] = policy.clone();
                }
                if let Some(reviewer) = params.get("approvalsReviewer") {
                    permissions["approvalsReviewer"] = reviewer.clone();
                }
                if let Some(sandbox) = params.get("sandboxPolicy") {
                    permissions["sandbox"] = sandbox.clone();
                }
                event(&state.thread.lock().unwrap(), &state.cwd.lock().unwrap(),
                    json!({"type": "permissions", "settings": *permissions}));
                out.send(json!({"id": id, "result": {}}));
            }
            Some("thread/unsubscribe") => out.send(json!({"id": id, "result": {}})),
            Some("turn/steer") => {
                let running = state.current.lock().unwrap().clone();
                if running.is_some() && params["expectedTurnId"].as_str() == running.as_deref() {
                    let text: String = params["input"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|c| c["text"].as_str())
                        .collect();
                    let client_id = params["clientUserMessageId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    *state.context.lock().unwrap() = params["additionalContext"].clone();
                    state.steered.lock().unwrap().push((client_id, text));
                    out.send(json!({"id": id, "result": {"turnId": running}}));
                } else {
                    out.send(json!({"id": id, "error": {
                        "code": -32600,
                        "message": "no active turn matches expectedTurnId",
                    }}));
                }
            }
            Some("turn/interrupt") => {
                state.interrupted.store(true, Ordering::SeqCst);
                state.interrupt.notify_waiters();
                out.send(json!({"id": id, "result": {}}));
            }
            Some(_) => {
                if !id.is_null() {
                    out.send(json!({"id": id, "result": {}}));
                }
            }
            // A response to a request this side made.
            None => {
                if let Some(n) = id.as_u64() {
                    let decision = message["result"]["decision"]
                        .as_str()
                        .unwrap_or("error")
                        .to_string();
                    if let Some(tx) = state.answers.lock().unwrap().remove(&n) {
                        let _ = tx.send(decision);
                    }
                }
            }
        }
    }
}

/// Ask the host to approve `method`, and wait for its decision, or for an interrupt.
async fn ask(state: &State, method: &str, params: Value, decisions: Value) -> Option<String> {
    let n = state.next_server_request.fetch_add(1, Ordering::SeqCst);
    let (tx, rx) = oneshot::channel();
    state.answers.lock().unwrap().insert(n, tx);
    let mut params = params;
    params["availableDecisions"] = decisions;
    state
        .out
        .send(json!({"method": method, "id": n, "params": params}));
    let waiting = state.interrupt.notified();
    let decision = tokio::select! {
        decision = rx => decision.ok(),
        _ = waiting => None,
    };
    state.answers.lock().unwrap().remove(&n);
    state
        .out
        .notify("serverRequest/resolved", json!({"requestId": n}));
    decision
}

/// `voice: <the first five words of the voice line the last message carried>`, `-` with none.
fn voice_line(state: &State) -> String {
    let line = state.context.lock().unwrap()["wheel_voice"]["value"]
        .as_str()
        .map(|v| v.split_whitespace().take(5).collect::<Vec<_>>().join(" "));
    let heard = state.context.lock().unwrap()["wheel_heard"]["value"].as_str().map(|_| " (heard)").unwrap_or_default();
    format!("voice: {}{heard}", line.as_deref().unwrap_or("-"))
}

async fn run_turn(state: Arc<State>, turn: String, prompt: String, policy: String) {
    let out = &state.out;
    let thread = state.thread.lock().unwrap().clone();
    let cwd = state.cwd.lock().unwrap().clone();
    event(&thread, &cwd, json!({"type": "permissions", "settings": *state.permissions.lock().unwrap()}));
    task_started(&thread, &cwd);
    let at = |mut params: Value| {
        params["threadId"] = json!(thread);
        params["turnId"] = json!(turn);
        params
    };
    out.notify(
        "turn/started",
        json!({"threadId": thread, "turn": {"id": turn, "status": "inProgress", "items": []}}),
    );
    *state.current.lock().unwrap() = Some(turn.clone());
    // "slow start" is interrupted before Codex makes its `userMessage` item.
    if prompt.contains("slow start") {
        let waiting = state.interrupt.notified();
        if !state.interrupted.load(Ordering::SeqCst) {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                _ = waiting => {}
            }
        }
    }
    if !(prompt.contains("slow start") && state.interrupted.load(Ordering::SeqCst)) {
        let user =
            json!({"type": "userMessage", "id": "user", "content": [{"type": "text", "text": prompt}]});
        out.notify("item/started", at(json!({"item": user})));
        out.notify("item/completed", at(json!({"item": user})));
    }

    let mut reply = String::new();
    let mut say = |text: &str| {
        if !reply.is_empty() {
            reply.push_str(" | ");
        }
        reply.push_str(text);
    };
    if prompt.contains("die now") {
        std::process::exit(3);
    }
    if prompt.contains("think then hold") {
        let item = json!({"type": "reasoning", "id": "think-hold", "summary": ["thinking"], "content": []});
        out.notify("item/started", at(json!({"item": item})));
        out.notify("item/reasoning/summaryTextDelta", at(json!({"itemId": "think-hold", "delta": "thinking", "summaryIndex": 0})));
        out.notify("item/completed", at(json!({"item": item})));
        let waiting = state.interrupt.notified();
        if !state.interrupted.load(Ordering::SeqCst) {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(10)) => {}
                _ = waiting => {}
            }
        }
    }
    if let Some(rest) = prompt.split("hold first").nth(1) {
        let ms = rest.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(3000);
        let waiting = state.interrupt.notified();
        if !state.interrupted.load(Ordering::SeqCst) {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(ms)) => {}
                _ = waiting => {}
            }
        }
    }
    if let Some(file) = prompt.split("hold until ").nth(1).and_then(|rest| rest.split_whitespace().next()) {
        while !std::path::Path::new(file).exists() && !state.interrupted.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    if prompt.contains("show voice") {
        say(&voice_line(&state));
    }
    if prompt.contains("show setup") {
        let home = std::env::var("CODEX_HOME").unwrap_or_else(|_| "-".into());
        let brief = state.brief.lock().unwrap().clone();
        let first = brief
            .as_deref()
            .and_then(|b| b.lines().next())
            .unwrap_or("-")
            .to_string();
        say(&format!(
            "setup: codex_home={home} thread={thread} policy={policy}"
        ));
        say(&format!("brief: {first}"));
        say(&format!("permissions: {}", state.permissions.lock().unwrap()));
        let sandbox = state.sandbox.lock().unwrap().clone();
        say(&format!("sandbox: {}", sandbox.as_deref().unwrap_or("-")));
    }
    if prompt.contains("reflect") {
        let item = json!({"type": "reasoning", "id": "think", "summary": [], "content": []});
        out.notify("item/started", at(json!({"item": item})));
        for delta in ["pondering ", "the question"] {
            out.notify(
                "item/reasoning/summaryTextDelta",
                at(json!({"itemId": "think", "delta": delta, "summaryIndex": 0})),
            );
        }
        out.notify(
            "item/completed",
            at(json!({"item": {"type": "reasoning", "id": "think", "summary": ["pondering the question"], "content": []}})),
        );
    }
    if prompt.contains("permission") {
        let item = json!({"type": "commandExecution", "id": "call-1", "command": "/bin/zsh -lc 'rm -rf build'",
            "cwd": "/tmp", "commandActions": [{"type": "unknown", "command": "rm -rf build"}],
            "status": "inProgress", "aggregatedOutput": null, "exitCode": null});
        out.notify("item/started", at(json!({"item": item})));
        let decision = ask(
            &state,
            "item/commandExecution/requestApproval",
            at(json!({"kind": "command", "itemId": "call-1", "command": "/bin/zsh -lc 'rm -rf build'",
                "cwd": "/tmp", "reason": "Remove the build output", "commandActions": [{"type": "unknown", "command": "rm -rf build"}]})),
            json!(["accept", "acceptForSession", "cancel"]),
        )
        .await;
        let accepted = decision.as_deref().is_some_and(|d| d.starts_with("accept"));
        let mut done = item.clone();
        done["status"] = json!(if accepted { "completed" } else { "declined" });
        if accepted {
            done["aggregatedOutput"] = json!("removed build");
            done["exitCode"] = json!(0);
        }
        out.notify("item/completed", at(json!({"item": done})));
        say(&format!(
            "permission: {}",
            decision.as_deref().unwrap_or("none")
        ));
    }
    if prompt.contains("edit") {
        let item = json!({"type": "fileChange", "id": "call-2", "status": "inProgress", "changes": [
            {"path": "src/a.rs", "kind": {"type": "update", "move_path": null}, "diff": "@@\n-one\n+two\n"}]});
        out.notify("item/started", at(json!({"item": item})));
        let decision = ask(
            &state,
            "item/fileChange/requestApproval",
            at(json!({"itemId": "call-2"})),
            json!(null),
        )
        .await;
        let accepted = decision.as_deref().is_some_and(|d| d.starts_with("accept"));
        let mut done = item.clone();
        done["status"] = json!(if accepted { "completed" } else { "declined" });
        out.notify("item/completed", at(json!({"item": done})));
        say(&format!("edit: {}", decision.as_deref().unwrap_or("none")));
    }
    if prompt.contains("delete") {
        // A change set that only removes a file: the daemon calls it a delete.
        let item = json!({"type": "fileChange", "id": "call-9", "status": "inProgress", "changes": [
            {"path": "src/old.rs", "kind": {"type": "delete"}, "diff": ""}]});
        out.notify("item/started", at(json!({"item": item})));
        let mut done = item.clone();
        done["status"] = json!("completed");
        out.notify("item/completed", at(json!({"item": done})));
        say("deleted");
    }
    if prompt.contains("two line command") {
        let command = "/bin/bash -lc \"git status --short\nGOFLAGS=-buildvcs=false go test ./core/tracker\"";
        let item = json!({"type": "commandExecution", "id": "call-3", "command": command, "cwd": "/tmp",
            "commandActions": [], "status": "inProgress", "aggregatedOutput": null, "exitCode": null});
        out.notify("item/started", at(json!({"item": item})));
    }
    if prompt.contains("work slowly") {
        for _ in 0..300 {
            if state.interrupted.load(Ordering::SeqCst) || !state.steered.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    // Messages steered into the turn are taken in before its reply, each under the id it came with;
    // an interrupted turn discards them unread, as Codex does.
    let mut steered = std::mem::take(&mut *state.steered.lock().unwrap());
    if state.interrupted.load(Ordering::SeqCst) {
        steered.clear();
    }
    for (client_id, text) in &steered {
        let item = json!({"type": "userMessage", "id": format!("steered-{client_id}"), "clientId": client_id, "content": [{"type": "text", "text": text}]});
        out.notify("item/started", at(json!({"item": item})));
        out.notify("item/completed", at(json!({"item": item})));
    }

    let interrupted = state.interrupted.load(Ordering::SeqCst);
    if !interrupted {
        say(&format!("echo: {prompt}"));
        for (_, text) in &steered {
            if text.contains("show voice") {
                say(&voice_line(&state));
            }
            say(&format!("echo: {text}"));
        }
        let item =
            json!({"type": "agentMessage", "id": "reply", "text": "", "phase": "final_answer"});
        out.notify("item/started", at(json!({"item": item})));
        for chunk in reply.as_bytes().chunks(8) {
            out.notify(
                "item/agentMessage/delta",
                at(json!({"itemId": "reply", "delta": String::from_utf8_lossy(chunk)})),
            );
        }
        out.notify(
            "item/completed",
            at(json!({"item": {"type": "agentMessage", "id": "reply", "text": reply, "phase": "final_answer"}})),
        );
    }
    *state.current.lock().unwrap() = None;
    let count = state.turns.fetch_add(1, Ordering::SeqCst) + 1;
    out.notify(
        "thread/tokenUsage/updated",
        at(json!({"tokenUsage": {
            "total": {"totalTokens": count * 10_000},
            "last": {"totalTokens": count * 10_000},
            "modelContextWindow": WINDOW,
        }})),
    );
    if interrupted {
        event(&thread, &cwd, json!({"type": "turn_aborted"}));
    } else {
        let mut messages = vec![(state.client_id.lock().unwrap().clone(), prompt.as_str())];
        messages.extend(steered.iter().map(|(id, text)| (json!(id), text.as_str())));
        task_complete(&thread, &cwd, &messages, &reply);
    }
    out.notify(
        "turn/completed",
        json!({"threadId": thread, "turn": {
            "id": turn,
            "status": if interrupted { "interrupted" } else { "completed" },
            "items": [], "error": null,
        }}),
    );
}

/// A voice agent's turn: one scripted sentence, interruptible while a "slow voice" prompt waits.
async fn voice_turn(state: Arc<State>, turn: String, prompt: String) {
    let out = &state.out;
    let thread = state.thread.lock().unwrap().clone();
    let at = |mut params: Value| {
        params["threadId"] = json!(thread);
        params["turnId"] = json!(turn);
        params
    };
    out.notify("turn/started", json!({"threadId": thread, "turn": {"id": turn, "status": "inProgress", "items": []}}));
    *state.current.lock().unwrap() = Some(turn.clone());
    let waiting = state.interrupt.notified();
    let interrupted = prompt.contains("slow voice")
        && !state.interrupted.load(Ordering::SeqCst)
        && tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(3)) => false,
            _ = waiting => true,
        }
        || state.interrupted.load(Ordering::SeqCst);
    if !interrupted {
        let said = prompt.lines().nth(1).unwrap_or(&prompt).trim().trim_end_matches(['.', '!', '?']);
        let reply = format!("Voice says: {said}.");
        let item = json!({"type": "agentMessage", "id": "voice", "text": "", "phase": "final_answer"});
        out.notify("item/started", at(json!({"item": item})));
        out.notify("item/agentMessage/delta", at(json!({"itemId": "voice", "delta": reply})));
        out.notify("item/completed", at(json!({"item": {"type": "agentMessage", "id": "voice", "text": reply, "phase": "final_answer"}})));
    }
    *state.current.lock().unwrap() = None;
    state.turns.fetch_add(1, Ordering::SeqCst);
    out.notify("turn/completed", json!({"threadId": thread, "turn": {
        "id": turn,
        "status": if interrupted { "interrupted" } else { "completed" },
        "items": [], "error": null,
    }}));
}

/// The Codex TUI stand-in: see the module's last paragraph.
pub fn tui() -> std::io::Result<()> {
    use std::io::BufRead;
    let mut args = std::env::args().skip(1);
    let mut session = None;
    while let Some(arg) = args.next() {
        if arg == "resume" {
            session = args.next();
        }
    }
    let session = session.unwrap_or_else(made_up_id);
    let cwd = std::env::current_dir()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut out = std::io::stdout();
    for turn in turns(&session).unwrap_or_default() {
        let prompt = turn["items"][0]["content"][0]["text"]
            .as_str()
            .unwrap_or_default();
        writeln!(out, "> {prompt}")?;
        writeln!(
            out,
            "{}",
            turn["items"][1]["text"].as_str().unwrap_or_default()
        )?;
    }
    writeln!(out, "codex-fake {session} ready")?;
    out.flush()?;
    for line in std::io::stdin().lock().lines() {
        let prompt = line?.trim().to_string();
        if prompt == "/exit" {
            break;
        }
        if prompt.is_empty() {
            continue;
        }
        task_started(&session, &cwd);
        if prompt.contains("work slowly") {
            std::thread::sleep(Duration::from_secs(3));
        }
        let reply = format!("echo: {prompt}");
        task_complete(&session, &cwd, &[(Value::Null, prompt.as_str())], &reply);
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    Ok(())
}
