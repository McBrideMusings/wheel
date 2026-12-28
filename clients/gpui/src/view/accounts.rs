//! The model menu's Account section: which logins it offers and what picking one asks wheeld for.

use super::*;
use wheel_chat::{AccountChoice, LoginFact};

impl Client {
    /// The pane showing `agent`, and the harness it runs.
    fn agent_leaf(&self, agent: &str) -> Option<Leaf> {
        self.scene().0.into_iter().find(|p| p.leaf.kind == "agent" && p.leaf.agent.as_deref() == Some(agent)).map(|p| p.leaf)
    }

    /// The rows of `agent`'s Account section; empty when it has no choice to make, or its wheeld
    /// cannot reload a pane.
    pub(super) fn account_rows(&self, agent: &str) -> Vec<AccountChoice> {
        if !self.server_has("pane_reload") {
            return vec![];
        }
        let Some(footer) = self.transcripts.get(agent).and_then(|t| t.footer.as_ref()) else { return vec![] };
        let Some(harness) = self.agent_leaf(agent).and_then(|l| l.harness) else { return vec![] };
        let logins = self.settings.usage.agents.iter().find(|a| a.id == harness).map_or(&[][..], |a| &a.accounts[..]);
        let logins = logins.iter().map(|a| LoginFact {
            name: a.name.clone(),
            dirs: a.dirs.clone(),
            weekly_pct: a.usage.reading.as_ref().and_then(|r| r.windows.iter().find(|w| w.id == "weekly")).map(|w| w.pct),
        }).collect();
        wheel_chat::account_choices(harness, logins, footer.profile.clone(), footer.user_home.clone())
    }

    /// Move `agent`'s pane to the login of `row`. A switch already waiting in the queue is taken
    /// back first, since wheeld holds only one.
    pub(super) fn pick_account(&mut self, agent: &str, row: &AccountChoice) {
        self.press(format!("account {agent} {}", row.name));
        self.menu = None;
        let waiting = self.transcripts.get(agent).and_then(Transcript::queued_reload);
        if let Some(turn) = waiting {
            self.remove_queued(agent, turn);
        }
        if row.current {
            return;
        }
        let Some(leaf) = self.agent_leaf(agent) else { return };
        let Some(var) = leaf.harness.clone().and_then(wheel_chat::account_variable) else { return };
        let pane = leaf.mirror.as_ref().map_or(&leaf.id, |m| &m.source).clone();
        self.log(format!("account switch {pane} to {}", row.name));
        let set = std::collections::BTreeMap::from([(var, row.value.clone())]);
        self.send_layout(|req| ClientMsg::PaneReload { req: Some(req), pane, set, unset: vec![] });
    }
}
