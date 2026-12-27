//! A page asking the daemon to run a command: `wheel.run({command, cwd, env})`.
//!
//! The command is a shell string the daemon runs through `/bin/sh -c` in `cwd`, detached: it has
//! no time limit and outlives the request, because what it starts (a worker in a terminal pane, an
//! agent) is meant to keep going. It may call `wheel` or anything else (Wheel's bin directory is
//! first on its `PATH`, as for an agent); the daemon does not look inside it.
//!
//! A page can run any string it sends; what varies between two runs of one command is `env`, so a
//! page may send the same string with different variables.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::OnceCell;

use crate::server::AppState;

/// The longest command a page may ask for, in bytes.
const COMMAND_MAX: usize = 8 * 1024;

/// The longest value of one variable a page may set, in bytes.
const ENV_VALUE_MAX: usize = 4 * 1024;

/// How many variables a page may set.
const ENV_MAX: usize = 32;

/// How long a request waits for the command to end before answering that it is still running.
/// A command that fails at once (a program not found, a syntax error) is reported with its output;
/// one that outlives this is a worker, and the answer is that it started.
const QUICK: Duration = Duration::from_millis(1500);

/// The folder of the pane's data directory that holds one log per run. The pane does not reload
/// for what is written there.
pub(crate) const RUNS: &str = "runs";

/// How much of the end of a quickly failed command's output the answer carries, in bytes.
const OUTPUT_TAIL: usize = 2000;

/// What a page sends: the command, the directory to run it in and the variables for this run.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PageRun {
    command: String,
    cwd: String,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

/// Whether a page may set variable `name`: upper-case letters, digits and `_`, never one that
/// changes how the shell or the dynamic linker starts the program (`PATH`, `BASH_ENV`,
/// `DYLD_INSERT_LIBRARIES`…), or one Wheel sets itself (`WHEEL_*`). Without this a command
/// would run with whatever a page injected around it.
fn env_name_ok(name: &str) -> bool {
    const FORBIDDEN: &[&str] = &[
        "PATH",
        "HOME",
        "SHELL",
        "IFS",
        "ENV",
        "BASH_ENV",
        "PS4",
        "TMPDIR",
        "USER",
        "LOGNAME",
        "PWD",
        "OLDPWD",
        "SHELLOPTS",
        "BASHOPTS",
        "PROMPT_COMMAND",
    ];
    let mut chars = name.chars();
    let shaped = name.len() <= 64
        && chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    shaped
        && !FORBIDDEN.contains(&name)
        && !["WHEEL_", "DYLD_", "LD_", "BASH_FUNC_"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The end of `bytes` as text, at most [`OUTPUT_TAIL`] bytes of it.
fn tail(bytes: &[u8]) -> String {
    let from = bytes.len().saturating_sub(OUTPUT_TAIL);
    String::from_utf8_lossy(&bytes[from..]).trim().to_string()
}

impl PageRun {
    /// Refuse what no run could use: an empty or oversized command, a directory that is not an
    /// absolute existing one, a variable a page may not set.
    fn check(&self) -> Result<(), String> {
        if self.command.trim().is_empty() {
            return Err("the command is empty".into());
        }
        if self.command.len() > COMMAND_MAX {
            return Err(format!("the command is over {COMMAND_MAX} bytes"));
        }
        if !Path::new(&self.cwd).is_absolute() || !Path::new(&self.cwd).is_dir() {
            return Err(format!(
                "{} is not an existing absolute directory",
                self.cwd
            ));
        }
        if self.env.len() > ENV_MAX {
            return Err(format!("more than {ENV_MAX} variables"));
        }
        for (name, value) in &self.env {
            if !env_name_ok(name) {
                return Err(format!("a page may not set {name}"));
            }
            if value.len() > ENV_VALUE_MAX || value.contains('\0') {
                return Err(format!("the value of {name} is too long or holds a NUL"));
            }
        }
        Ok(())
    }
}

/// How many button-press logs `toast-runs` keeps.
const TOAST_LOGS: usize = 50;

/// One cell per running button command: every press of it waits for the one run.
pub(crate) type ToastRunning = Mutex<HashMap<(String, Option<String>, Option<String>), Arc<OnceCell<Result<(), String>>>>>;

/// Delete all but the newest `keep` logs in `dir`; their names are the time they started.
fn prune_logs(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut logs: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    logs.sort();
    for old in &logs[..logs.len().saturating_sub(keep)] {
        let _ = std::fs::remove_file(old);
    }
}

impl AppState {
    /// `/bin/sh -c command` in `cwd`, writing to a new log under `runs`, in its own process group.
    /// It reaches this daemon through `wheel`, as an agent does.
    fn logged_shell(&self, runs: &Path, command: &str, cwd: &Path, child: crate::tokens::Child) -> Result<(tokio::process::Command, PathBuf), String> {
        std::fs::create_dir_all(runs).map_err(|e| format!("make {}: {e}", runs.display()))?;
        let log = runs.join(format!("{}.log", unix_ms()));
        let out = std::fs::File::create(&log).map_err(|e| format!("make {}: {e}", log.display()))?;
        let err = out.try_clone().map_err(|e| e.to_string())?;
        let mut shell = tokio::process::Command::new("/bin/sh");
        shell
            .arg("-c")
            .arg(command)
            .current_dir(cwd)
            // Where `wheel` reaches this daemon, and Wheel's bin first on PATH, as for an agent.
            .envs(crate::shell::command_env(self.control.lock().unwrap().as_ref(), &self.instance_dir, &self.path(), &child))
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            // Its own group and not killed with this request: a worker outlives the click.
            .process_group(0)
            .kill_on_drop(false);
        Ok((shell, log))
    }

    /// Run `req` for web pane `pane`. Answers once the command has started: with
    /// its exit status and output when it ended within [`QUICK`], otherwise with its pid. An error
    /// when the pane shows no artifact, the request is unusable or the pane shows no artifact.
    pub(crate) async fn page_run(
        self: &Arc<Self>,
        pane: &str,
        req: PageRun,
    ) -> Result<Value, String> {
        req.check()?;
        self.page(pane)?;
        let (artifact, space_dir, space) = self
            .web_pane_artifact(pane)
            .ok_or_else(|| format!("{pane} is not a web pane"))?;
        let data = self.pane_data_dir(pane)?;
        let (command, cwd) = (req.command.clone(), req.cwd.clone());

        let (mut shell, log) = self.logged_shell(&data.join(RUNS), &command, Path::new(&cwd), crate::tokens::Child::Pane(pane.to_string()))?;
        shell
            .env("WHEEL_PANE", pane)
            // The pane's own space, so the `wheel` commands it runs act there, not on the active one.
            .env("WHEEL_SPACE", &space)
            .env("WHEEL_SPACE_DIR", &space_dir)
            .env("WHEEL_DATA_DIR", &data);
        for (name, value) in &req.env {
            shell.env(name, value);
        }
        let mut child = shell.spawn().map_err(|e| format!("run {command:?}: {e}"))?;
        let pid = child.id();
        if let Some(pid) = pid {
            crate::handoff::outlives_restart(pid);
        }
        tracing::info!(%pane, %space, name = artifact.name(), %command, %cwd, ?pid, vars = ?req.env.keys().collect::<Vec<_>>(), log = %log.display(), "page run started");
        let name = artifact.name().to_string();
        let ended = tokio::spawn(async move {
            let status = child.wait().await;
            tracing::info!(name, ?pid, ?status, "page run ended");
            if let Some(pid) = pid {
                crate::handoff::ended(pid);
            }
            status
        });
        match tokio::time::timeout(QUICK, ended).await {
            Ok(Ok(Ok(status))) => {
                let output = tail(&std::fs::read(&log).unwrap_or_default());
                Ok(
                    json!({"started": true, "pid": pid, "exit": status.code(), "output": output, "log": log}),
                )
            }
            _ => Ok(json!({"started": true, "pid": pid, "running": true, "log": log})),
        }
    }

    /// Run a clicked toast button's command. A press while that command still runs, from this
    /// window or another, gets the running one's answer rather than starting it again.
    pub(crate) async fn toast_run(&self, label: &str, command: &str, dir: Option<&str>, pane: Option<&str>) -> Result<(), String> {
        let key = (command.to_owned(), dir.map(str::to_owned), pane.map(str::to_owned));
        let cell = self.toast_running.lock().unwrap().entry(key.clone()).or_default().clone();
        let answer = cell.get_or_init(|| self.run_button(label, command, dir, pane)).await.clone();
        let mut running = self.toast_running.lock().unwrap();
        if running.get(&key).is_some_and(|at| Arc::ptr_eq(at, &cell)) {
            running.remove(&key);
        }
        answer
    }

    /// Run a button's command as from `pane`, and wait for it: an `Err` is the last
    /// line it printed. Like a page's run it writes to a log rather than a pipe, so a process it
    /// leaves in the background holds nothing open, and it outlives a restart of wheeld.
    async fn run_button(&self, label: &str, command: &str, dir: Option<&str>, pane: Option<&str>) -> Result<(), String> {
        let dir = dir.map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(PathBuf::from)).unwrap_or_else(|| "/".into());
        let (mut shell, log) = self.logged_shell(&self.instance_dir.join("toast-runs"), command, &dir, pane.map_or(crate::tokens::Child::Other, |p| crate::tokens::Child::Pane(p.to_string())))?;
        prune_logs(&self.instance_dir.join("toast-runs"), TOAST_LOGS);
        if let Some(pane) = pane {
            shell.env("WHEEL_PANE", pane);
            let space = self.spaces.lock().unwrap().spaces.iter().find(|s| crate::spaces::space_find(s, pane).is_some()).map(|s| s.id.clone());
            if let Some(space) = space {
                shell.env("WHEEL_SPACE", space);
            }
        }
        let mut child = shell.spawn().map_err(|e| format!("run in {}: {e}", dir.display()))?;
        let pid = child.id();
        if let Some(pid) = pid {
            crate::handoff::outlives_restart(pid);
        }
        tracing::info!(%label, ?pane, dir = %dir.display(), ?pid, log = %log.display(), "toast run started");
        let status = child.wait().await;
        tracing::info!(%label, ?pid, ?status, "toast run ended");
        if let Some(pid) = pid {
            crate::handoff::ended(pid);
        }
        let status = status.map_err(|e| e.to_string())?;
        if status.success() {
            return Ok(());
        }
        let printed = tail(&std::fs::read(&log).unwrap_or_default());
        Err(match printed.lines().rev().find(|l| !l.trim().is_empty()) {
            Some(line) => line.chars().take(300).collect(),
            None => status.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page that could set `PATH`, `BASH_ENV` or `DYLD_INSERT_LIBRARIES` would run code of its own
    /// inside a command by its text alone.
    #[test]
    fn only_the_newest_logs_are_kept() {
        let dir = std::env::temp_dir().join(format!("wheel-prune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["100.log", "200.log", "300.log"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        prune_logs(&dir, 2);
        assert!(!dir.join("100.log").exists() && dir.join("200.log").exists() && dir.join("300.log").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_page_cannot_change_how_a_command_starts() {
        for name in [
            "PATH",
            "BASH_ENV",
            "ENV",
            "IFS",
            "DYLD_INSERT_LIBRARIES",
            "LD_PRELOAD",
            "WHEEL_PANE",
            "BASH_FUNC_x%%",
            "lower",
            "1ABC",
            "",
        ] {
            assert!(!env_name_ok(name), "{name} must be refused");
        }
        for name in ["PR_NUMBER", "PR_BRANCH", "A1"] {
            assert!(env_name_ok(name), "{name} must be allowed");
        }
    }
}
