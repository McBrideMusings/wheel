//! What closing a pane would stop (`pane_running`): a client asks before it closes, and warns only
//! for a pane that is running a process.

use wheel_proto::{AgentState, PaneKind, PaneStatus, ReportedStatus, RunningPane, TermProgram};

use crate::server::AppState;
use crate::spaces::space_panes;

/// A shell with no script: at its prompt it is the terminal itself, not a program running in it.
fn is_idle_shell(program: &TermProgram) -> bool {
    wheel_proto::SHELLS.contains(&program.name.as_str()) && program.script.is_none()
}

/// What a terminal runs: its foreground program unless that is the shell at its prompt, else a job
/// the shell holds in the background or stopped. `program_of` answers none for a zombie.
fn job(shell: u32, foreground: Option<u32>) -> Option<TermProgram> {
    if let Some(front) = foreground.and_then(crate::program::program_of) {
        if foreground != Some(shell) || !is_idle_shell(&front) {
            return Some(front);
        }
    }
    child_job(shell)
}

/// The first program under `parent` that is not an idle shell. A shell child with nothing under it
/// is the shell forked on its way to a program, or for its own prompt.
fn child_job(parent: u32) -> Option<TermProgram> {
    crate::handoff::children_of(parent).into_iter().find_map(|child| {
        let program = crate::program::program_of(child)?;
        if is_idle_shell(&program) {
            child_job(child)
        } else {
            Some(program)
        }
    })
}

impl AppState {
    pub(crate) fn pane_running(&self, panes: &[String]) -> Vec<RunningPane> {
        let kinds: Vec<(String, PaneKind)> = {
            let spaces = self.spaces();
            spaces
                .spaces
                .iter()
                .flat_map(|s| space_panes(s))
                .filter(|(id, _)| panes.iter().any(|p| p == id))
                .map(|(id, kind)| (id.to_string(), kind.clone()))
                .collect()
        };
        let running: Vec<RunningPane> = kinds
            .into_iter()
            .filter_map(|(pane, kind)| match kind {
                PaneKind::Agent { agent, harness, .. } => {
                    let found = self.agent(&agent).ok()?;
                    let state = found.state();
                    let alive = matches!(state, AgentState::Starting | AgentState::Ready | AgentState::Busy { .. } | AgentState::Switching);
                    alive.then(|| RunningPane {
                        pane,
                        name: harness,
                        agent: true,
                        working: matches!(state, AgentState::Busy { .. }) || found.background() > 0,
                    })
                }
                PaneKind::Terminal { term, agent, .. } => {
                    let held = self.term(&term).filter(|t| t.info().alive)?;
                    let program = job(held.info().pid?, held.foreground())?;
                    let reported = self.reports.lock().unwrap().get(&term).map(|r| r.status);
                    let working = matches!(reported, Some(ReportedStatus::Working))
                        || matches!(held.program_status(), Some(PaneStatus::Working { .. }));
                    Some(match agent {
                        Some(agent) => RunningPane { pane, name: agent.name, agent: true, working },
                        None => RunningPane { pane, name: program.script.unwrap_or(program.name), agent: false, working },
                    })
                }
                _ => None,
            })
            .collect();
        let found: Vec<String> = running.iter().map(|r| format!("{}:{}", r.pane, r.name)).collect();
        tracing::info!(asked = panes.len(), running = %found.join(","), "panes running");
        running
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(name: &str, script: Option<&str>) -> TermProgram {
        TermProgram { name: name.into(), path: String::new(), argv0: name.into(), script: script.map(Into::into) }
    }

    #[test]
    fn only_a_shell_with_no_script_is_idle() {
        assert!(is_idle_shell(&program("zsh", None)));
        assert!(!is_idle_shell(&program("bash", Some("build.sh"))));
        assert!(!is_idle_shell(&program("sleep", None)));
    }
}
