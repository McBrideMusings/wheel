//! An agent pane's footer and header filled by a command (ADR-0035): `[chat.footer] command` and
//! `[chat.header] command`, resolved for the pane's space, run through `/bin/sh -c` in the pane's
//! directory with an agent pane's environment and a JSON context on stdin. The printed lines go to
//! clients in the agent's `agent_footer`; clients draw them with their ANSI colours.
//!
//! A zone runs when the agent starts, when its context, state or directory changes, when a
//! setting changes (a `settings` broadcast, which a hand edit of a `wheel.toml` also sends), and
//! every `every` seconds when that is above zero. Changes that arrive while a command runs are
//! gathered into one more run.

use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::broadcast::{self, error::RecvError, error::TryRecvError};
use tokio::time::Instant;
use wheel_proto::{ServerMsg, ZoneText};

use crate::agent::Agent;
use crate::server::AppState;
use crate::spaces::space_panes;

/// How long a zone command may run before it is killed and the zone says so.
const LIMIT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Zone {
    Footer,
    Header,
}

const ZONES: [Zone; 2] = [Zone::Footer, Zone::Header];

impl Zone {
    fn table(self) -> &'static str {
        match self {
            Zone::Footer => "chat.footer",
            Zone::Header => "chat.header",
        }
    }
}

/// One zone's settings as the pane's space resolves them.
#[derive(Clone, Debug, Default, PartialEq)]
struct Setup {
    command: String,
    every: u64,
    /// The lines the zone keeps: `chat.footer.lines` for the footer, one for the header.
    reserve: u32,
}

/// The settings both zones run with, from one listing for `space`.
fn setups(state: &AppState, space: &str) -> [Setup; 2] {
    let settings = match state.settings_ls(Some(space)) {
        Ok((_, settings)) => settings,
        Err(e) => {
            tracing::warn!(%space, error = %e, "zone settings unreadable");
            return Default::default();
        }
    };
    let get = |id: String| settings.iter().find(|s| s.key == id).map(|s| s.value.clone()).unwrap_or_default();
    ZONES.map(|zone| {
        let table = zone.table();
        Setup {
            command: get(format!("{table}.command")),
            every: get(format!("{table}.every")).parse().unwrap_or(0),
            reserve: match zone {
                Zone::Footer => get(format!("{table}.lines")).parse().unwrap_or(1),
                Zone::Header => 1,
            },
        }
    })
}

/// Whether `msg` changes what a zone of agent `name` would print. `dir` is the directory the
/// agent's footer last named, so the agent's own footer updates (a zone's text among them) start
/// no run unless the directory moved.
fn triggers(msg: &ServerMsg, name: &str, dir: &mut String) -> bool {
    match msg {
        ServerMsg::AgentContext { agent, .. } | ServerMsg::AgentStateChanged { agent, .. } => agent == name,
        ServerMsg::AgentFooter { agent, footer } if agent == name => {
            let moved = footer.directory != *dir;
            dir.clone_from(&footer.directory);
            moved
        }
        ServerMsg::Settings { req: None, .. } => true,
        _ => false,
    }
}

impl AppState {
    /// Run the zone commands of agent `agent`, the agent in `pane`, for as long as it is this
    /// daemon's agent of that name. Call from inside the tokio runtime.
    pub(crate) fn watch_zones(&self, pane: &str, agent: &Arc<Agent>) {
        let rx = self.global.subscribe();
        tokio::spawn(run(self.me.clone(), Arc::downgrade(agent), pane.to_owned(), rx));
    }

    /// The space `pane` is in: its id, name and directory.
    fn space_of_pane(&self, pane: &str) -> Option<(String, String, String)> {
        self.spaces()
            .spaces
            .iter()
            .find(|s| space_panes(s).into_iter().any(|(p, _)| p == pane))
            .map(|s| (s.id.clone(), s.name.clone(), s.cwd.clone()))
    }
}

async fn run(state: Weak<AppState>, agent: Weak<Agent>, pane: String, mut rx: broadcast::Receiver<ServerMsg>) {
    let Some((name, mut dir)) = agent.upgrade().map(|a| (a.name.clone(), a.footer().directory)) else { return };
    // Which zones run next, and when each runs again on its own.
    let mut pending = [true, true];
    let mut due: [Option<Instant>; 2] = [None, None];
    loop {
        if pending.iter().any(|p| *p) {
            // Everything that arrived meanwhile is folded into this run.
            loop {
                match rx.try_recv() {
                    Ok(msg) => {
                        if triggers(&msg, &name, &mut dir) {
                            pending = [true, true];
                        }
                    }
                    Err(TryRecvError::Lagged(_)) => pending = [true, true],
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Closed) => return,
                }
            }
            let (Some(state), Some(agent)) = (state.upgrade(), agent.upgrade()) else { return };
            // An agent ended, or replaced by one of the same name, stops its zones.
            if !state.agent(&name).is_ok_and(|a| Arc::ptr_eq(&a, &agent)) {
                return;
            }
            let Some(space) = state.space_of_pane(&pane) else { return };
            let setups = setups(&state, &space.0);
            let input = context(&state, &agent, &pane, &space).to_string();
            for (i, zone) in ZONES.into_iter().enumerate() {
                if !std::mem::take(&mut pending[i]) {
                    continue;
                }
                let setup = &setups[i];
                due[i] = (setup.every > 0 && !setup.command.is_empty()).then(|| Instant::now() + Duration::from_secs(setup.every));
                let text = match setup.command.is_empty() {
                    true => None,
                    false => {
                        let cwd = agent_dir(&agent);
                        let lines = print(&setup.command, &cwd, &state.agent_env(&pane), input.as_bytes(), setup.reserve as usize, zone).await;
                        Some(ZoneText { lines, reserve: setup.reserve })
                    }
                };
                agent.set_zone(zone, text);
            }
        }
        let next = due.iter().flatten().min().copied();
        tokio::select! {
            msg = rx.recv() => match msg {
                Ok(msg) => if triggers(&msg, &name, &mut dir) { pending = [true, true] },
                Err(RecvError::Lagged(_)) => pending = [true, true],
                Err(RecvError::Closed) => return,
            },
            _ = tokio::time::sleep_until(next.unwrap_or_else(Instant::now)), if next.is_some() => {
                let now = Instant::now();
                for i in 0..2 {
                    if due[i].is_some_and(|d| d <= now) {
                        pending[i] = true;
                    }
                }
            }
        }
    }
}

/// The directory the pane works in, as its footer names it from the agent's start on.
fn agent_dir(agent: &Agent) -> PathBuf {
    PathBuf::from(agent.footer().directory)
}

/// What a zone command reads on stdin: the space, the pane, the agent and what its footer
/// shows, and the login it runs with and that login's usage reading.
fn context(state: &AppState, agent: &Agent, pane: &str, (id, name, dir): &(String, String, String)) -> serde_json::Value {
    let harness = agent.harness().name();
    let footer = agent.footer();
    let found = state.login_of(harness, agent.home());
    json!({
        "space": { "id": id, "name": name, "directory": dir },
        "pane": pane,
        "agent": {
            "name": agent.name,
            "harness": harness,
            "state": agent.state(),
            "context": agent.context(),
            "directory": agent_dir(agent),
            "branch": footer.branch,
            "added": footer.added,
            "removed": footer.removed,
            "background": footer.tasks.len(),
        },
        "home": found.as_ref().map(|(home, _)| home),
        "login": state.agent_login(harness, agent.home()),
        "account": found.and_then(|(_, account)| account),
    })
}

/// Run `command` and keep the first `keep` lines it printed. A command that cannot start, runs
/// past [`LIMIT`] or fails without printing shows why in its one line, so the person sees it.
async fn print(command: &str, cwd: &std::path::Path, env: &[(String, String)], input: &[u8], keep: usize, zone: Zone) -> Vec<String> {
    let table = zone.table();
    let mut child = match Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
        .current_dir(cwd)
        .envs(env.iter().cloned())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(child) => child,
        Err(e) => return vec![format!("{table}.command did not start: {e}")],
    };
    let stdin = child.stdin.take();
    let ran = tokio::time::timeout(LIMIT, async move {
        if let Some(mut stdin) = stdin {
            // A command that never reads its context closes the pipe; that is not an error.
            let _ = stdin.write_all(input).await;
        }
        child.wait_with_output().await
    })
    .await;
    match ran {
        Err(_) => vec![format!("{table}.command ran past {} s and was stopped", LIMIT.as_secs())],
        Ok(Err(e)) => vec![format!("{table}.command: {e}")],
        Ok(Ok(out)) => {
            let lines = lines_of(&out.stdout, keep);
            if !lines.is_empty() || out.status.success() {
                return lines;
            }
            let why = lines_of(&out.stderr, 1).pop().unwrap_or_default();
            vec![format!("{table}.command failed ({}){}", out.status, if why.is_empty() { String::new() } else { format!(": {why}") })]
        }
    }
}

/// The first `keep` lines of `bytes`, each without its line end.
fn lines_of(bytes: &[u8], keep: usize) -> Vec<String> {
    String::from_utf8_lossy(bytes).lines().take(keep).map(|l| l.trim_end_matches('\r').to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wheel_proto::AgentFooter;

    #[test]
    fn lines_keep_their_colours_and_stop_at_the_reserve() {
        assert_eq!(lines_of(b"\x1b[31mred\x1b[0m\r\ntwo\nthree\n", 2), vec!["\x1b[31mred\x1b[0m", "two"]);
        assert!(lines_of(b"", 2).is_empty());
    }

    #[test]
    fn only_the_agents_own_changes_and_settings_start_a_run() {
        let mut dir = "/a".to_string();
        let footer = |d: &str| ServerMsg::AgentFooter { agent: "w1".into(), footer: AgentFooter { directory: d.into(), ..AgentFooter::default() } };
        assert!(!triggers(&footer("/a"), "w1", &mut dir), "a zone's own update must not run it again");
        assert!(triggers(&footer("/b"), "w1", &mut dir));
        assert_eq!(dir, "/b");
        assert!(triggers(&ServerMsg::AgentContext { agent: "w1".into(), context: None }, "w1", &mut dir));
        assert!(!triggers(&ServerMsg::AgentContext { agent: "w2".into(), context: None }, "w1", &mut dir));
        assert!(triggers(&ServerMsg::Settings { req: None, space: None, settings: vec![] }, "w1", &mut dir));
        assert!(!triggers(&ServerMsg::Settings { req: Some(3), space: None, settings: vec![] }, "w1", &mut dir), "a reply to one asker changes nothing");
    }

    #[tokio::test]
    async fn a_command_reads_its_context_and_a_failure_says_why() {
        let dir = std::env::temp_dir();
        let got = print("read l; printf 'got %s\\n' \"$l\"", &dir, &[], b"ctx\n", 2, Zone::Footer).await;
        assert_eq!(got, vec!["got ctx"]);
        let failed = print("echo nope >&2; exit 3", &dir, &[], b"", 1, Zone::Header).await;
        assert_eq!(failed.len(), 1);
        assert!(failed[0].starts_with("chat.header.command failed") && failed[0].ends_with(": nope"), "{failed:?}");
    }
}
