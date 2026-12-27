//! What each pane and space asks of the person: `needs_you`, `stopped`, `working` or `idle`. The
//! daemon derives it from each agent's state and the permission requests waiting, and
//! tells every client when a value changes.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::broadcast::error::RecvError;
use wheel_proto::{Node, PaneKind, PaneStatus, ReportedStatus, ServerMsg, AgentState};

use crate::server::AppState;
use crate::spaces::{space_panes, Spaces};

/// The statuses last sent, so a recompute that gives the same values sends nothing.
#[derive(Default)]
pub(crate) struct StatusBook {
    panes: HashMap<String, PaneStatus>,
    spaces: HashMap<String, PaneStatus>,
    /// Counts every finish and every show, so two moments compare without a clock.
    tick: u64,
    /// The agent panes in a turn as of the last recompute: an agent busy or waiting on a
    /// permission, a terminal agent working or waiting. Starting up is not a turn.
    turning: std::collections::HashSet<String>,
    /// The tick at which each agent pane's turn last ended.
    finished: HashMap<String, u64>,
    /// The tick at which any client last showed each pane, or stopped showing it.
    shown: HashMap<String, u64>,
}

impl StatusBook {
    /// The status last sent for `pane`.
    pub(crate) fn pane(&self, pane: &str) -> Option<&PaneStatus> {
        self.panes.get(pane)
    }

    /// A turn ended after the pane was last shown. Held back while a client shows it now.
    fn is_done(&self, pane: &str, showing: bool) -> bool {
        !showing && self.finished.get(pane).is_some_and(|f| *f > self.shown.get(pane).copied().unwrap_or(0))
    }
}

/// One space's panes and its own status, as of one recompute.
struct SpaceStatus {
    id: String,
    panes: Vec<String>,
    status: Option<PaneStatus>,
}

/// A pane's status from its agent's state and the permission requests waiting on it.
/// An agent with `background` tasks running is working while it waits for a prompt.
pub(crate) fn pane_status(
    state: Option<&AgentState>,
    waiting: u32,
    background: u32,
    note: Option<crate::agent::Note>,
) -> Option<PaneStatus> {
    if waiting > 0 {
        return Some(PaneStatus::NeedsYou {
            waiting,
            reason: None,
        });
    }
    Some(match state? {
        // The reason is one line; the whole message is in the transcript's error.
        AgentState::Failed { message } | AgentState::GaveUp { message, .. } => PaneStatus::Stopped {
            reason: message.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_owned),
        },
        AgentState::Busy { .. } | AgentState::Starting | AgentState::Switching => working(note),
        AgentState::Ready if background > 0 => working(note),
        AgentState::Ready | AgentState::Unknown(_) => PaneStatus::Idle,
    })
}

fn working(note: Option<crate::agent::Note>) -> PaneStatus {
    let (note, phase) = note.map_or((None, None), |(words, phase)| (Some(words), phase.map(str::to_owned)));
    PaneStatus::Working { progress: None, note, phase }
}

impl AppState {
    /// Every pane's status and every space's, as of now.
    fn statuses(
        &self,
        spaces: &Spaces,
        done: &dyn Fn(&str) -> bool,
        turning: &mut std::collections::HashSet<String>,
    ) -> (HashMap<String, PaneStatus>, Vec<SpaceStatus>) {
        let perms = self.perms.list();
        let reports = self.reports.lock().unwrap().clone();
        let waiting = |who: &str| perms.iter().filter(|p| p.agent == who).count() as u32;
        let mut by_pane = HashMap::new();
        let mut by_space = Vec::new();
        for space in &spaces.spaces {
            let mut ids = Vec::new();
            let mut found = Vec::new();
            for (pane, kind) in space_panes(space) {
                ids.push(pane.to_string());
                let status = match kind {
                    PaneKind::Agent { agent, .. } => {
                        let found = self.agent(agent).ok();
                        let state = found.as_ref().map(|s| s.state());
                        let background = found.as_ref().map_or(0, |s| s.background());
                        // An agent that is not running has no state, and no status until it is.
                        pane_status(state.as_ref(), waiting(agent), background, found.as_ref().and_then(|s| s.note()))
                    }
                    // A refresh command's request names the web pane, not an agent.
                    PaneKind::Web { .. } => Some(waiting(pane))
                        .filter(|n| *n > 0)
                        .map(|waiting| PaneStatus::NeedsYou {
                            waiting,
                            reason: None,
                        }),
                    // A terminal's agent says for itself, through the hooks its wrapper added, and
                    // any program in it through OSC 7501 or OSC 9;4; the higher rank shows.
                    PaneKind::Terminal { term, agent, .. } => {
                        let hook = agent.as_ref().and(reports.get(term)).map(|reported| match reported.status {
                            ReportedStatus::NeedsYou => PaneStatus::NeedsYou {
                                waiting: 1,
                                reason: reported.reason.clone(),
                            },
                            ReportedStatus::Working => PaneStatus::Working { progress: None, note: None, phase: None },
                            ReportedStatus::Idle => PaneStatus::Idle,
                        });
                        let program = self.terms.lock().unwrap().get(term).and_then(|h| h.term.program_status());
                        PaneStatus::of_space(hook.into_iter().chain(program))
                    }
                    _ => None,
                };
                let in_turn = match kind {
                    PaneKind::Agent { agent, .. } => {
                        waiting(agent) > 0
                            || self.agent(agent).is_ok_and(|a| {
                                matches!(a.state(), AgentState::Busy { .. }) || a.background() > 0
                            })
                    }
                    PaneKind::Terminal { .. } => matches!(
                        status,
                        Some(PaneStatus::Working { .. } | PaneStatus::NeedsYou { .. })
                    ),
                    _ => false,
                };
                if in_turn {
                    turning.insert(pane.to_string());
                }
                let status = match status {
                    Some(PaneStatus::Idle) if done(pane) => Some(PaneStatus::Done),
                    other => other,
                };
                if let Some(status) = status {
                    by_pane.insert(pane.to_string(), status.clone());
                    found.push(status);
                }
            }
            by_space.push(SpaceStatus {
                id: space.id.clone(),
                panes: ids,
                status: PaneStatus::of_space(found),
            });
        }
        (by_pane, by_space)
    }

    /// The layout for a reader that asks: `listing`'s, with every pane's and space's status.
    pub(crate) fn with_statuses(&self, mut spaces: Spaces) -> Spaces {
        let done = self.done_panes();
        let (by_pane, by_space) = self.statuses(&spaces, &|p| done.contains(p), &mut Default::default());
        for (space, computed) in spaces.spaces.iter_mut().zip(by_space) {
            space.status = computed.status;
            for tree in space.trees_mut() {
                set_pane_statuses(tree, &by_pane);
            }
        }
        spaces
    }

    /// Recompute every status and send `status_changed` for each one that differs from the last
    /// sent.
    pub(crate) fn refresh_statuses(&self) {
        let spaces = self.spaces();
        self.program_status_seen(&spaces);
        // A turn ended when a pane that was in a turn is now idle; this pass reads statuses
        // without the done mark, which the second pass adds.
        let mut turning = std::collections::HashSet::new();
        let raw = self.statuses(&spaces, &|_| false, &mut turning).0;
        let showing = |pane: &str| self.views.shows(pane);
        let mut book = self.statuses.lock().unwrap();
        for (pane, status) in &raw {
            if book.turning.contains(pane) && *status == PaneStatus::Idle {
                book.tick += 1;
                let tick = book.tick;
                book.finished.insert(pane.clone(), tick);
            }
        }
        book.turning = turning;
        book.finished.retain(|pane, _| raw.contains_key(pane));
        book.shown.retain(|pane, _| raw.contains_key(pane));
        let done: std::collections::HashSet<String> = raw
            .keys()
            .filter(|pane| book.is_done(pane, showing(pane)))
            .cloned()
            .collect();
        let (by_pane, by_space) = self.statuses(&spaces, &|p| done.contains(p), &mut Default::default());
        let mut sent = Vec::new();
        for SpaceStatus {
            id: space,
            panes: pane_ids,
            status: space_status,
        } in &by_space
        {
            let old_space = book.spaces.get(space).cloned();
            let mut any = false;
            for pane in pane_ids {
                let (old, new) = (book.panes.get(pane).cloned(), by_pane.get(pane).cloned());
                if old == new {
                    continue;
                }
                any = true;
                tracing::info!(%pane, %space, old = ?old, new = ?new, space_old = ?old_space, space_new = ?space_status, "status changed");
                sent.push(ServerMsg::StatusChanged {
                    space: space.clone(),
                    pane: Some(pane.clone()),
                    status: new,
                    space_status: space_status.clone(),
                });
            }
            if !any && old_space != *space_status {
                // A pane closed or changed kind elsewhere than in this space's own list.
                tracing::info!(%space, old = ?old_space, new = ?space_status, "space status changed");
                sent.push(ServerMsg::StatusChanged {
                    space: space.clone(),
                    pane: None,
                    status: None,
                    space_status: space_status.clone(),
                });
            }
        }
        book.panes = by_pane;
        book.spaces = by_space
            .into_iter()
            .filter_map(|s| s.status.map(|status| (s.id, status)))
            .collect();
        drop(book);
        // The layout file says which panes are in a turn ([`AppState::mid_turn_panes`]), so a
        // wheeld that stops by any means tells them so when it is back: every change of state can
        // start or end a turn, and the file is written when the set differs from the one in it.
        {
            let spaces = self.spaces.lock().unwrap();
            let written = self.saved_mid_turn.lock().unwrap().clone();
            let unfinished = self.saved_unfinished.lock().unwrap().clone();
            if self.mid_turn_panes(&spaces) != written || self.unfinished_messages(&spaces) != unfinished {
                self.save_state(&spaces);
            }
        }
        let changed = !sent.is_empty();
        for msg in sent {
            let _ = self.global.send(msg);
        }
        if changed {
            self.publish_builtin_feeds(&self.spaces.lock().unwrap());
        }
    }
}

impl AppState {
    /// The panes a client showed or stopped showing just now: each counts as shown at this
    /// moment, so a turn that ended before it reads as seen and one that ends after it as done.
    pub(crate) fn panes_shown(&self, panes: &[String]) {
        if panes.is_empty() {
            return;
        }
        {
            let mut book = self.statuses.lock().unwrap();
            for pane in panes {
                book.tick += 1;
                let tick = book.tick;
                book.shown.insert(pane.clone(), tick);
            }
        }
        self.refresh_statuses();
    }

    /// Mark every pane of `space` seen (`space_read`): a finished turn reads idle, and its
    /// terminals' done and error records go.
    pub(crate) fn space_read(&self, space: &str) -> Result<(), String> {
        let spaces = self.spaces();
        let held = spaces.spaces.iter().find(|s| s.id == space).ok_or_else(|| format!("no space {space}"))?;
        let mut panes = Vec::new();
        for (pane, kind) in space_panes(held) {
            if let PaneKind::Terminal { term, .. } = kind {
                if let Some(term) = self.term(term) {
                    term.program_status_seen();
                }
            }
            panes.push(pane.to_string());
        }
        tracing::info!(%space, panes = panes.len(), "space marked read");
        self.panes_shown(&panes);
        Ok(())
    }

    /// A program's done or error record waits for the person; a client showing its pane is the
    /// person seeing it, whether it was shown before the record came or after.
    fn program_status_seen(&self, spaces: &Spaces) {
        let terms = self.terms.lock().unwrap();
        for (pane, kind) in spaces.spaces.iter().flat_map(|space| space_panes(space)) {
            if let PaneKind::Terminal { term, .. } = kind {
                if let Some(held) = terms.get(term).filter(|_| self.views.shows(pane)) {
                    held.term.program_status_seen();
                }
            }
        }
    }

    /// The panes whose last turn ended after they were last shown, and that no client shows now.
    fn done_panes(&self) -> std::collections::HashSet<String> {
        let book = self.statuses.lock().unwrap();
        book.finished
            .keys()
            .filter(|pane| book.is_done(pane, self.views.shows(pane)))
            .cloned()
            .collect()
    }
}

fn set_pane_statuses(node: &mut Node, by_pane: &HashMap<String, PaneStatus>) {
    match node {
        Node::Pane { id, status, .. } => *status = by_pane.get(id).cloned(),
        Node::Split { a, b, .. } => {
            set_pane_statuses(a, by_pane);
            set_pane_statuses(b, by_pane);
        }
    }
}

/// Follow the events that change a status and recompute on each, from the first event the state
/// sent: the subscription is the one taken when the state was made, so a turn an agent started
/// and ended while a restore ran is still seen. A second call follows from now.
pub(crate) fn follow(state: Arc<AppState>) {
    let taken = state.status_events.lock().unwrap().take();
    let mut events = taken.unwrap_or_else(|| state.global.subscribe());
    tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(
                    ServerMsg::AgentStateChanged { .. }
                    | ServerMsg::AgentFooter { .. }
                    | ServerMsg::PermRequested { .. }
                    | ServerMsg::PermResolved { .. }
                    | ServerMsg::Spaces { .. },
                )
                | Err(RecvError::Lagged(_)) => state.refresh_statuses(),
                Ok(_) => {}
                Err(RecvError::Closed) => return,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ready_agent_with_background_tasks_is_working() {
        assert_eq!(pane_status(Some(&AgentState::Ready), 0, 0, None), Some(PaneStatus::Idle));
        assert_eq!(pane_status(Some(&AgentState::Ready), 0, 2, None), Some(PaneStatus::Working { progress: None, note: None, phase: None }));
    }

    #[test]
    fn a_stopped_agent_gives_its_messages_first_line_as_the_reason() {
        let failed = AgentState::Failed { message: "\n  spawn failed: no such file\nat line 2".into() };
        assert_eq!(pane_status(Some(&failed), 0, 0, None), Some(PaneStatus::Stopped { reason: Some("spawn failed: no such file".into()) }));
        let gave_up = AgentState::GaveUp { tries: 3, message: " \n".into() };
        assert_eq!(pane_status(Some(&gave_up), 0, 0, None), Some(PaneStatus::Stopped { reason: None }));
    }

    #[test]
    fn a_request_waiting_outranks_background_tasks() {
        assert!(matches!(
            pane_status(Some(&AgentState::Ready), 1, 2, None),
            Some(PaneStatus::NeedsYou { waiting: 1, .. })
        ));
    }
}
