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
    /// The name a person or an agent gave the pane.
    pub name: Option<String>,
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
    /// What a working agent is doing, as its wheeld's status says.
    pub fn note(&self) -> Option<(String, Option<crate::running::Phase>)> {
        match &self.status {
            Some(PaneStatus::Working { note: Some(note), phase, .. }) => Some((note.clone(), phase.as_deref().and_then(crate::running::Phase::from_wire))),
            _ => None,
        }
    }
    pub fn rank_title(&self) -> &'static str {
        wheel_chat::CardState::ALL[self.rank().min(4)].heading()
    }
    pub fn working(&self) -> bool {
        matches!(self.status, Some(PaneStatus::Working { .. }))
    }
    /// What a row is called: the pane's name, else its conversation title, else the agent.
    pub fn label(&self) -> &str {
        self.name.as_deref().or(self.title.as_deref()).unwrap_or(&self.agent)
    }
}

/// One agent of one server, in a list of every server's agents.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerAgent {
    /// The server's key (`local`, or a paired server's id), what `directory::show_pane_of` takes.
    pub server: String,
    pub server_name: String,
    pub row: AgentRow,
}

/// Every agent of every server given as (key, name, spaces), most in need first; within a rank,
/// servers in the order given and each server's layout order.
pub fn across<'a>(servers: impl IntoIterator<Item = (&'a str, &'a str, &'a [Space])>) -> Vec<ServerAgent> {
    let mut all: Vec<ServerAgent> = servers
        .into_iter()
        .flat_map(|(key, name, spaces)| rows(spaces).into_iter().map(move |row| ServerAgent { server: key.to_owned(), server_name: name.to_owned(), row }))
        .collect();
    all.sort_by_key(|a| a.row.rank());
    all
}

/// How many of `list` wait on the person.
pub fn waiting(list: &[ServerAgent]) -> usize {
    list.iter().filter(|a| a.row.needs_you()).count()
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
                name: leaf.name.clone().filter(|n| !n.is_empty()),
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
        Leaf { id: id.into(), kind: kind.into(), label: String::new(), term: None, url: None, scope: None, agent: agent.map(Into::into), harness: harness.map(Into::into), status, name: None, title: None, visited: vec![], mirror: None, quiet: false, program: None, files: None, page: None }
    }

    #[test]
    fn agents_sort_by_need_and_a_terminal_agent_is_listed() {
        let space = Space {
            id: "s1".into(),
            name: "wheel".into(),
            root: Tree::Pane(leaf("p1", "agent", Some("w1"), Some("claude"), Some(PaneStatus::Idle))),
            backgrounded: vec![
                Tree::Pane(leaf("p2", "agent", Some("w2"), Some("codex"), Some(PaneStatus::NeedsYou { waiting: 1, reason: None }))),
                Tree::Pane(leaf("p3", "terminal", None, Some("claude"), Some(PaneStatus::Working { progress: None, note: None, phase: None }))),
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

    fn one(id: &str, pane: Leaf) -> Space {
        Space { id: id.into(), name: id.into(), root: Tree::Pane(pane), backgrounded: vec![], dirs: Default::default(), status: None, popped: vec![], frames: Default::default(), background: false, muted: false }
    }

    #[test]
    fn every_server_merges_needing_you_first_in_server_order() {
        let mac = [
            one("s1", leaf("p1", "agent", Some("w1"), Some("claude"), Some(PaneStatus::Working { progress: None, note: None, phase: None }))),
            one("s2", leaf("p2", "agent", Some("w2"), Some("claude"), Some(PaneStatus::NeedsYou { waiting: 1, reason: None }))),
        ];
        let mut named = leaf("p9", "agent", Some("w9"), Some("codex"), Some(PaneStatus::NeedsYou { waiting: 1, reason: None }));
        named.name = Some("Fix deploy".into());
        named.title = Some("ignored title".into());
        let dev = [one("s9", named), one("s8", leaf("p8", "agent", Some("w8"), Some("claude"), Some(PaneStatus::Idle)))];
        let list = across([("local", "This Mac", &mac[..]), ("dev1", "dev", &dev[..])]);
        let order: Vec<(&str, &str, &str)> = list.iter().map(|a| (a.server.as_str(), a.server_name.as_str(), a.row.pane.as_str())).collect();
        assert_eq!(order, vec![("local", "This Mac", "p2"), ("dev1", "dev", "p9"), ("local", "This Mac", "p1"), ("dev1", "dev", "p8")]);
        assert_eq!(waiting(&list), 2);
        assert_eq!((list[1].row.label(), list[0].row.label()), ("Fix deploy", "w2"));
        assert!(across(std::iter::empty()).is_empty());
    }
}
