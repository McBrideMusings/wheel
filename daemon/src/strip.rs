//! The window's bottom row filled by wheeld: a plugin's items (`strip.artifact`, ADR-0035), or
//! the line of `[strip] command`, resolved for each
//! space (the project's over this machine's), run through `/bin/sh -c` in the space's directory
//! with an agent pane's environment and a JSON context on stdin. The last line it printed goes to
//! clients as `strip_changed` and into `status`'s `strips`; clients draw it with its ANSI colours.
//!
//! A space's command runs when it is set or changed, when the space's panes or its agents' states
//! change, when the usage board changes, and every `strip.every` seconds when that is above zero.
//! Changes that arrive while commands run are gathered into one more round.
use crate::spaces::SpaceDir;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Weak;
use std::time::Duration;

use serde_json::json;
use tokio::sync::broadcast::{self, error::RecvError, error::TryRecvError};
use tokio::time::Instant;
use wheel_proto::{Node, PaneKind, ServerMsg, SpaceInfo, StripText, UsageBoard};

use crate::server::AppState;
use crate::spaces::space_panes;

/// The settings table, as a failure line names it.
const TABLE: &str = "strip";

/// What a broadcast asks of the loop: every space looked at again (`All`), or only the spaces
/// whose panes or agents might have changed (`Spaces`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Wake {
    All,
    Spaces,
}

fn wake(msg: &ServerMsg) -> Option<Wake> {
    match msg {
        ServerMsg::UsageChanged { .. } | ServerMsg::Settings { req: None, .. } => Some(Wake::All),
        ServerMsg::Spaces { .. } | ServerMsg::AgentStateChanged { .. } | ServerMsg::AgentTitle { .. } => Some(Wake::Spaces),
        _ => None,
    }
}

/// One space's command as its settings resolve it.
fn setup(state: &AppState, space: &str) -> (String, u64) {
    let settings = match state.settings_ls(Some(space)) {
        Ok((_, settings)) => settings,
        Err(e) => {
            tracing::warn!(%space, error = %e, "strip settings unreadable");
            return Default::default();
        }
    };
    let get = |id: &str| settings.iter().find(|s| s.key == id).map(|s| s.value.clone()).unwrap_or_default();
    (get("strip.command").trim().to_owned(), get("strip.every").parse().unwrap_or(0))
}

/// What one space's command last ran with, so a round runs only the commands whose input moved.
struct Last {
    command: String,
    space: serde_json::Value,
    due: Option<Instant>,
}

impl AppState {
    /// Start the loop that runs every space's `[strip] command`. Call once, inside the tokio runtime.
    pub fn start_strips(&self) {
        let rx = self.global.subscribe();
        tokio::spawn(run(self.me.clone(), rx));
    }

    /// What each space's strip command last printed, by space id.
    pub(crate) fn strips(&self) -> Vec<StripText> {
        let mut all: Vec<StripText> = self.strips.lock().unwrap().values().cloned().collect();
        all.sort_by(|a, b| a.space.cmp(&b.space));
        all
    }

    /// Drop a plugin's items from a space's row; a command's line stays.
    fn clear_strip_items(&self, space: &str) {
        let filled = self.strips.lock().unwrap().get(space).is_some_and(|t| t.items.is_some());
        if filled {
            self.set_strip(space, None);
        }
    }

    /// Keep `text` as `space`'s strip (none: wheeld fills nothing there) and tell every client
    /// when it differs from what they were told.
    fn set_strip(&self, space: &str, text: Option<StripText>) {
        let mut strips = self.strips.lock().unwrap();
        let changed = match &text {
            Some(t) => strips.insert(space.to_owned(), t.clone()).as_ref() != Some(t),
            None => strips.remove(space).is_some(),
        };
        drop(strips);
        if changed {
            let _ = self.global.send(ServerMsg::StripChanged { space: space.to_owned(), strip: text });
        }
    }
}

async fn run(state: Weak<AppState>, mut rx: broadcast::Receiver<ServerMsg>) {
    let mut last: HashMap<String, Last> = HashMap::new();
    let mut pending = Some(Wake::All);
    let mut plugins: HashMap<String, Option<crate::items::Following>> = HashMap::new();
    loop {
        if let Some(mut asked) = pending.take() {
            // Everything that arrived meanwhile is folded into this round.
            loop {
                match rx.try_recv() {
                    Ok(msg) => {
                        if wake(&msg) == Some(Wake::All) {
                            asked = Wake::All;
                        }
                    }
                    Err(TryRecvError::Lagged(_)) => asked = Wake::All,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Closed) => return,
                }
            }
            let Some(state) = state.upgrade() else { return };
            round(&state, &mut last, asked == Wake::All).await;
            plugin_strips(&state, &mut plugins);
        }
        let next = last.values().filter_map(|l| l.due).min();
        tokio::select! {
            msg = rx.recv() => match msg {
                Ok(msg) => pending = wake(&msg),
                Err(RecvError::Lagged(_)) => pending = Some(Wake::All),
                Err(RecvError::Closed) => return,
            },
            _ = tokio::time::sleep_until(next.unwrap_or_else(Instant::now)), if next.is_some() => pending = Some(Wake::Spaces),
        }
    }
}

/// Run each space's command that is due: set or changed, its space part of the context moved,
/// its timer passed, or `all` (the usage board or a setting changed). Spaces gone, or whose
/// command was removed, are dropped and their clients told.
async fn round(state: &AppState, last: &mut HashMap<String, Last>, all: bool) {
    let spaces = state.spaces().spaces;
    let live: HashSet<&str> = spaces.iter().map(|s| s.id.as_str()).collect();
    for gone in last.keys().filter(|id| !live.contains(id.as_str())).cloned().collect::<Vec<_>>() {
        last.remove(&gone);
        state.set_strip(&gone, None);
    }
    let board = state.usage_board();
    let now = Instant::now();
    let mut jobs = Vec::new();
    for space in &spaces {
        let (command, every) = setup(state, &space.id);
        if command.is_empty() {
            if last.remove(&space.id).is_some() {
                state.set_strip(&space.id, None);
            }
            continue;
        }
        let part = space_part(state, space);
        let fresh = last.get(&space.id).is_none_or(|l| l.command != command);
        let due = fresh || all || last.get(&space.id).is_some_and(|l| l.space != part || l.due.is_some_and(|d| d <= now));
        if !due {
            continue;
        }
        let input = context(&part, &board).to_string();
        let runs = if fresh { 1 } else { state.strips.lock().unwrap().get(&space.id).map_or(1, |t| t.runs + 1) };
        let env = env(state, space);
        jobs.push(async move {
            let (line, exit) =
                print(&command, Path::new(&space.dir()), &env, input.as_bytes()).await;
            (
                space,
                command,
                every,
                part,
                StripText {
                    space: space.id.clone(),
                    command: String::new(),
                    line,
                    items: None,
                    exit,
                    runs,
                },
            )
        });
    }
    // Every due space at once, so one slow command holds back no other space's row.
    for (space, command, every, part, mut text) in futures_util::future::join_all(jobs).await {
        text.command.clone_from(&command);
        last.insert(space.id.clone(), Last { command, space: part, due: (every > 0).then(|| Instant::now() + Duration::from_secs(every)) });
        state.set_strip(&space.id, Some(text));
    }
}

/// Fill each space's strip from the plugin pane its `strip.artifact` names, when no command is set.
fn plugin_strips(state: &AppState, following: &mut HashMap<String, Option<crate::items::Following>>) {
    let spaces = state.spaces().spaces;
    following.retain(|id, _| {
        let live = spaces.iter().any(|s| &s.id == id);
        if !live {
            state.clear_strip_items(id);
        }
        live
    });
    for space in &spaces {
        let settings = state.settings_ls(Some(&space.id)).map(|(_, s)| s).unwrap_or_default();
        let get = |key: &str| settings.iter().find(|s| s.key == key).map(|s| s.value.clone()).unwrap_or_default();
        let source = get("strip.command").trim().is_empty().then(|| state.items_source(&space.dir(), "strip.artifact", &get("strip.artifact"))).flatten();
        let read = source.map(|source| crate::items::Read::new(source, |plugin, entry| wheel_proto::row_address(&space.id, plugin, entry), json!({ "space": space.id, "target": space.dir() })));
        let id = space.id.clone();
        let weak = state.me.clone();
        crate::items::follow(&state.me, following.entry(space.id.clone()).or_default(), read, move |items| {
            if let Some(state) = weak.upgrade() {
                match items {
                    Some(items) => state.set_strip(&id, Some(StripText { space: id.clone(), command: String::new(), line: String::new(), items: Some(items), exit: None, runs: 0 })),
                    None => state.clear_strip_items(&id),
                }
            }
        });
    }
}

/// The environment the command runs with: an agent pane's, with no pane of its own, and the space.
fn env(state: &AppState, space: &SpaceInfo) -> Vec<(String, String)> {
    let mut env = state.command_env(None);
    env.push(("WHEEL_SPACE".into(), space.id.clone()));
    env.push(("WHEEL_SPACE_DIR".into(), space.dir()));
    env
}

/// The space's part of the context: the space, each of its panes, and the state of each agent.
fn space_part(state: &AppState, space: &SpaceInfo) -> serde_json::Value {
    let names: HashMap<String, Option<String>> = space.trees().flat_map(leaves).collect();
    let mut panes = Vec::new();
    let mut agents = Vec::new();
    for (id, kind) in space_panes(space) {
        let (kind_name, extra) = match kind {
            PaneKind::Empty { .. } => ("empty", json!({})),
            PaneKind::Settings { .. } => ("settings", json!({})),
            PaneKind::Terminal { agent, .. } => (
                "terminal",
                json!({ "cwd": space.pane_cwd(id), "agent": agent.as_ref().map(|a| &a.name) }),
            ),
            PaneKind::Web { artifact, .. } => ("web", json!({ "artifact": artifact.name() })),
            PaneKind::Browser { url, .. } => ("browser", json!({ "url": url })),
            PaneKind::Plugin { plugin, pane, .. } => ("plugin", json!({ "plugin": plugin, "plugin_pane": pane })),
            PaneKind::Mirror { source, .. } => ("mirror", json!({ "source": source })),
            PaneKind::Files { root, file, .. } => ("files", json!({ "root": root, "file": file })),
            PaneKind::Unknown(_) => ("unknown", json!({})),
            PaneKind::Agent { agent, harness, .. } => {
                agents.push(json!({
                    "name": agent,
                    "harness": harness,
                    "pane": id,
                    "state": state.agent(agent).ok().map(|a| a.state()),
                }));
                ("agent", json!({ "agent": agent }))
            }
        };
        let mut pane = json!({ "id": id, "kind": kind_name, "name": names.get(id).cloned().flatten() });
        if let (Some(pane), serde_json::Value::Object(extra)) = (pane.as_object_mut(), extra) {
            pane.extend(extra);
        }
        panes.push(pane);
    }
    json!({
        "space": { "id": space.id, "name": space.name, "directory": space.dir() },
        "panes": panes,
        "agents": agents,
    })
}

/// Every pane leaf under `node` with the name it was given.
fn leaves(node: &Node) -> Vec<(String, Option<String>)> {
    match node {
        Node::Pane { id, name, .. } => vec![(id.clone(), name.clone())],
        Node::Split { a, b, .. } => leaves(a).into_iter().chain(leaves(b)).collect(),
    }
}

/// What the command reads on stdin: the space's part and the usage board.
fn context(part: &serde_json::Value, board: &UsageBoard) -> serde_json::Value {
    let mut context = part.clone();
    context["usage"] = json!(board);
    context
}

/// Run `command` and keep the last non-empty line it printed and its exit status. A command
/// that cannot start, runs too long or fails without printing gets why as its line.
async fn print(command: &str, cwd: &Path, env: &[(String, String)], input: &[u8]) -> (String, Option<i32>) {
    match crate::zone::shell(command, cwd, env, input, TABLE).await {
        Err(why) => (why, None),
        Ok((out, status, err)) => {
            let line = String::from_utf8_lossy(&out).lines().map(|l| l.trim_end_matches('\r')).rfind(|l| !l.trim().is_empty()).unwrap_or_default().to_owned();
            let exit = status.and_then(|s| s.code());
            match status.filter(|s| !s.success() && line.is_empty()) {
                Some(status) => (crate::zone::failure(TABLE, status, &err), exit),
                None => (line, exit),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_last_printed_line_is_kept_and_a_failure_says_why() {
        let dir = std::env::temp_dir();
        let got = print("read l; printf 'one\\n\\x1b[31m%s\\x1b[0m\\n\\n' \"$l\"", &dir, &[], b"ctx\n").await;
        assert_eq!(got, ("\x1b[31mctx\x1b[0m".to_owned(), Some(0)));
        let failed = print("echo nope >&2; exit 3", &dir, &[], b"").await;
        assert_eq!(failed, ("strip.command failed (exit status: 3): nope".to_owned(), Some(3)));
        let printed_then_failed = print("echo half; exit 2", &dir, &[], b"").await;
        assert_eq!(printed_then_failed, ("half".to_owned(), Some(2)), "a line printed before failing still shows");
    }

    #[test]
    fn only_changes_a_strip_reads_wake_it() {
        assert_eq!(wake(&ServerMsg::Settings { req: None, space: None, settings: vec![] }), Some(Wake::All));
        assert_eq!(wake(&ServerMsg::Settings { req: Some(1), space: None, settings: vec![] }), None, "a reply to one asker changes nothing");
        assert_eq!(wake(&ServerMsg::UsageChanged { board: UsageBoard::default() }), Some(Wake::All));
        assert_eq!(wake(&ServerMsg::StripChanged { space: "s1".into(), strip: None }), None, "its own broadcast must not run it again");
    }
}
