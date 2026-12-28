//! An agent pane's footer and header filled by a command (ADR-0035): `[chat.footer] command` and
//! `[chat.header] command`, resolved for the pane's space, run through `/bin/sh -c` in the pane's
//! directory with an agent pane's environment and a JSON context on stdin. The printed lines go to
//! clients in the agent's `agent_footer`; clients draw them with their ANSI colours.
//!
//! A zone runs when the agent starts, when its context, state or directory changes, when a
//! setting changes (a `settings` broadcast, which a hand edit of a `wheel.toml` also sends), and
//! every `every` seconds when that is above zero. Changes that arrive while a command runs are
//! gathered into one more run.
use crate::spaces::SpaceDir;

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
        self.watch_footer_items(pane, agent);
        let rx = self.global.subscribe();
        tokio::spawn(run(self.me.clone(), Arc::downgrade(agent), pane.to_owned(), rx));
    }

    /// The space `pane` is in: its id, name and directory.
    pub(crate) fn space_of_pane(&self, pane: &str) -> Option<(String, String, String)> {
        self.spaces()
            .spaces
            .iter()
            .find(|s| space_panes(s).into_iter().any(|(p, _)| p == pane))
            .map(|s| (s.id.clone(), s.name.clone(), s.dir()))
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

/// The `wheel.agent.footer` feed's value for the agent in `pane`: the zone context a command reads, plus the footer
/// items `chat.footer.items` lists, the background tasks by kind and how many logins the harness has, which a plugin
/// pane draws the footer from (ADR-0035). None while `pane` is in no space.
pub(crate) fn footer_value(state: &AppState, agent: &Agent, pane: &str) -> Option<serde_json::Value> {
    let space = state.space_of_pane(pane)?;
    let mut value = context(state, agent, pane, &space);
    let harness = agent.harness().name();
    let footer = agent.footer();
    let count = |kind: wheel_proto::TaskKind| footer.tasks.iter().filter(|t| t.kind == kind).count();
    let items = state
        .settings_ls(Some(&space.0))
        .ok()
        .and_then(|(_, settings)| settings.into_iter().find(|s| s.key == "chat.footer.items").map(|s| s.value))
        .unwrap_or_default();
    let logins = state.usage_board().agents.iter().find(|a| a.id == harness).map_or(0, |a| a.accounts.len());
    let agent_value = value["agent"].as_object_mut()?;
    agent_value.insert("shells".into(), count(wheel_proto::TaskKind::Shell).into());
    agent_value.insert("agents".into(), count(wheel_proto::TaskKind::Agent).into());
    value["items"] = items.split(',').map(str::trim).filter(|i| !i.is_empty()).collect();
    value["logins"] = logins.into();
    value["provider"] = agent.model_provider().into();
    value["home_dir"] = std::env::var("HOME").unwrap_or_default().into();
    Some(value)
}

/// Whether `msg` changes the footer feed of agent `name`.
pub(crate) fn footer_changed_by(msg: &ServerMsg, name: &str) -> bool {
    match msg {
        ServerMsg::AgentContext { agent, .. } | ServerMsg::AgentStateChanged { agent, .. } | ServerMsg::AgentFooter { agent, .. } | ServerMsg::AgentConfig { agent, .. } => agent == name,
        ServerMsg::Settings { req: None, .. } | ServerMsg::UsageChanged { .. } => true,
        _ => false,
    }
}

/// The most a zone command's output is read, stdout and stderr each: a command that prints
/// forever is stopped here instead of filling wheeld's memory.
const CAP: u64 = 64 * 1024;

/// The command's process group, killed when its run is over however it ended, so nothing it
/// started outlives it (a `sleep` past [`LIMIT`], a pipeline still printing past [`CAP`]).
struct Group(u32);

impl Drop for Group {
    fn drop(&mut self) {
        // Started with `process_group(0)`, so the group id is the shell's pid.
        crate::procs::kill_group(self.0 as libc::pid_t);
    }
}

/// Run `command` and keep the first `keep` lines it printed. A command that cannot start, runs
/// past [`LIMIT`] or fails without printing shows why in its one line, so the person sees it.
async fn print(command: &str, cwd: &std::path::Path, env: &[(String, String)], input: &[u8], keep: usize, zone: Zone) -> Vec<String> {
    let table = zone.table();
    match shell(command, cwd, env, input, table).await {
        Err(why) => vec![why],
        Ok((out, status, err)) => {
            let lines = lines_of(&out, keep);
            let Some(status) = status.filter(|s| !s.success() && lines.is_empty()) else { return lines };
            vec![failure(table, status, &err)]
        }
    }
}

/// The one line a command that failed without printing shows: its status and its error output's
/// first line.
pub(crate) fn failure(table: &str, status: std::process::ExitStatus, err: &[u8]) -> String {
    let why = lines_of(err, 1).pop().unwrap_or_default();
    format!("{table}.command failed ({status}){}", if why.is_empty() { String::new() } else { format!(": {why}") })
}

/// Run `command` through `/bin/sh -c` in `cwd` with `env`, `input` on its stdin, for at most
/// [`LIMIT`]: what it printed on stdout, its exit (none when it was still printing at [`CAP`]) and
/// its error output. An error is why it did not run to the end, `table` naming the setting.
pub(crate) async fn shell(command: &str, cwd: &std::path::Path, env: &[(String, String)], input: &[u8], table: &str) -> Result<(Vec<u8>, Option<std::process::ExitStatus>, Vec<u8>), String> {
    use tokio::io::AsyncReadExt;
    let mut child = match Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
        .current_dir(cwd)
        .envs(env.iter().cloned())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
    {
        Ok(child) => child,
        Err(e) => return Err(format!("{table}.command did not start: {e}")),
    };
    let _group = child.id().map(Group);
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let ran = tokio::time::timeout(LIMIT, async move {
        if let Some(mut stdin) = stdin {
            // A command that never reads its context closes the pipe; that is not an error.
            let _ = stdin.write_all(input).await;
        }
        let mut out = Vec::new();
        if let Some(stdout) = stdout {
            stdout.take(CAP).read_to_end(&mut out).await?;
        }
        // Still printing at the cap: its lines are in hand, and the group is killed on return.
        if out.len() as u64 >= CAP {
            return Ok((out, None, Vec::new()));
        }
        let status = child.wait().await?;
        let mut err = Vec::new();
        if let Some(stderr) = stderr {
            stderr.take(CAP).read_to_end(&mut err).await?;
        }
        Ok::<_, std::io::Error>((out, Some(status), err))
    })
    .await;
    match ran {
        Err(_) => Err(format!("{table}.command ran past {} s and was stopped", LIMIT.as_secs())),
        Ok(Err(e)) => Err(format!("{table}.command: {e}")),
        Ok(Ok(done)) => Ok(done),
    }
}

/// The first `keep` lines of `bytes`, each without its line end.
pub(crate) fn lines_of(bytes: &[u8], keep: usize) -> Vec<String> {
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
        // Endless output stops at the cap with its first lines kept, and the command is killed.
        let endless = print("yes zone", &dir, &[], b"", 2, Zone::Footer).await;
        assert_eq!(endless, vec!["zone", "zone"]);
    }

    #[tokio::test]
    async fn a_command_past_the_limit_takes_what_it_started_with_it() {
        let dir = std::env::temp_dir();
        let marker = format!("wheel-zone-test-{}", std::process::id());
        let run = tokio::spawn({
            let marker = marker.clone();
            async move { print(&format!("sleep 600 & echo $! > {}/{marker}; wait", std::env::temp_dir().display()), &dir, &[], b"", 1, Zone::Footer).await }
        });
        let got = run.await.unwrap();
        assert!(got[0].contains("ran past"), "{got:?}");
        let pid: i32 = std::fs::read_to_string(std::env::temp_dir().join(&marker)).unwrap().trim().parse().unwrap();
        let _ = std::fs::remove_file(std::env::temp_dir().join(&marker));
        // SIGKILL is delivered at once; the child is gone or a zombie reaped by launchd.
        let gone = crate::test_support::until_hung().any(|()| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            unsafe { libc::kill(pid, 0) != 0 }
        });
        assert!(gone, "the command's sleep {pid} outlived it");
    }
}
