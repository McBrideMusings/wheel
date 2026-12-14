//! Every agent of a server as one list, most in need first, as the iPhone's agents sheet shows it
//! (`apple/iOS/Sources/AgentsTab.swift` `agentRows`): agent panes, and terminal panes running a
//! coding agent wheeld has seen.
use crate::{layout::Space, status, transcript::Transcript};
use wheel_proto::PaneStatus;

/// One agent, as a tile draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentRow {
    pub pane: String,
    /// The agent's name; for a terminal, the coding agent it runs.
    pub agent: String,
    pub harness: String,
    pub space: String,
    pub space_name: String,
    /// The pane's conversation title, when its program set one.
    pub title: Option<String>,
    pub status: Option<PaneStatus>,
    /// The pane runs backgrounded, shown nowhere.
    pub backgrounded: bool,
    /// An agent pane, whose conversation a client can attach to; a terminal's agent has none.
    pub attachable: bool,
}

impl AgentRow {
    /// Where the row sorts: 0 waits on the person, then stopped, working, done, idle.
    pub fn rank(&self) -> usize {
        self.status.as_ref().map_or(status::RANKS.len() - 1, status::order)
    }
    pub fn needs_you(&self) -> bool {
        self.rank() == 0
    }
    /// The rank's words, as a tile in the panes list shows them.
    pub fn rank_title(&self) -> &'static str {
        ["Needs you", "Stopped", "Working", "Done", "Idle"][self.rank().min(4)]
    }
    pub fn working(&self) -> bool {
        matches!(self.status, Some(PaneStatus::Working { .. }))
    }
}

/// Every agent of `spaces`, most in need first, layout order within a rank. A mirror is the pane
/// it mirrors, listed where that pane is.
pub fn rows<'a>(spaces: impl IntoIterator<Item = &'a Space>) -> Vec<AgentRow> {
    let mut rows: Vec<AgentRow> = vec![];
    for space in spaces {
        let tray: Vec<String> = space.backgrounded.iter().flat_map(crate::layout::leaves_of).map(|l| l.id.clone()).collect();
        for leaf in space.all().filter(|l| l.mirror.is_none()) {
            let (agent, harness, attachable) = match leaf.kind.as_str() {
                "agent" => match &leaf.agent {
                    Some(agent) => (agent.clone(), leaf.harness.clone().unwrap_or_default(), true),
                    None => continue,
                },
                "terminal" => match &leaf.harness {
                    Some(found) => (found.clone(), found.clone(), false),
                    None => continue,
                },
                _ => continue,
            };
            rows.push(AgentRow {
                pane: leaf.id.clone(),
                agent,
                harness,
                space: space.id.clone(),
                space_name: space.name.clone(),
                title: leaf.title.clone().filter(|t| !t.is_empty()),
                status: leaf.status.clone(),
                backgrounded: tray.contains(&leaf.id),
                attachable,
            });
        }
    }
    rows.sort_by_key(AgentRow::rank);
    rows
}

/// The agent's last message to the person: its latest reply, on one line; never a tool call, a
/// thought or what the person sent.
pub fn last_message(t: &Transcript) -> Option<String> {
    t.rows.iter().rev().find_map(|row| match &row.kind {
        crate::transcript::Kind::Reply(text) => {
            let flat = text.split('\n').map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
            (!flat.is_empty()).then_some(flat)
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Leaf, Tree};

    fn leaf(id: &str, kind: &str, agent: Option<&str>, harness: Option<&str>, status: Option<PaneStatus>) -> Leaf {
        Leaf { id: id.into(), kind: kind.into(), label: String::new(), term: None, url: None, scope: None, agent: agent.map(Into::into), harness: harness.map(Into::into), status, name: None, title: None, visited: vec![], mirror: None, quiet: false, program: None, files: None }
    }

    #[test]
    fn agents_sort_by_need_and_a_terminal_agent_is_listed() {
        let space = Space {
            id: "s1".into(),
            name: "wheel".into(),
            root: Tree::Pane(leaf("p1", "agent", Some("w1"), Some("claude"), Some(PaneStatus::Idle))),
            backgrounded: vec![
                Tree::Pane(leaf("p2", "agent", Some("w2"), Some("codex"), Some(PaneStatus::NeedsYou { waiting: 1, reason: None }))),
                Tree::Pane(leaf("p3", "terminal", None, Some("claude"), Some(PaneStatus::Working { progress: None }))),
                Tree::Pane(leaf("p4", "terminal", None, None, None)),
            ],
            dirs: Default::default(),
            status: None,
            popped: vec![],
            frames: Default::default(),
            background: false,
            muted: false,
        };
        let rows = rows([&space]);
        let order: Vec<(&str, bool, bool)> = rows.iter().map(|r| (r.pane.as_str(), r.backgrounded, r.attachable)).collect();
        assert_eq!(order, vec![("p2", true, true), ("p3", true, false), ("p1", false, true)]);
        assert!(rows[0].needs_you() && rows[1].working());
        assert_eq!(rows[1].agent, "claude");
    }
}
