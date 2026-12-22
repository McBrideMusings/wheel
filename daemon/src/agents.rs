//! Verbs on an agent pane's agent, addressed by pane id or agent name. Every request that
//! names an agent reaches it through `resolve_agent`, so one resolver and one set of rules (what
//! an agent in `gave_up` accepts, what a cancel with no turn does) serve them all.

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use wheel_proto::{PaneKind, AgentState};

use crate::server::AppState;
use crate::agent::Agent;
use crate::spaces::agent_panes;

/// An agent and the pane that owns it; `pane` is unset once the pane has gone.
pub(crate) struct AgentRef {
    pub pane: Option<String>,
    pub agent: Arc<Agent>,
}

/// What `wait` returns.
#[derive(Debug, Serialize)]
pub struct AgentWaited {
    pub pane: String,
    pub agent: String,
    pub state: AgentState,
    /// False when the timeout passed with the agent not ready.
    pub ready: bool,
}

/// The agent other than `asking` that is in conversation `id`, or is being moved into it: two agents
/// writing one transcript would fork it.
pub(crate) fn conversation_holder(
    switching_into: &std::collections::HashMap<String, String>,
    agents: &std::collections::HashMap<String, Arc<Agent>>,
    id: &str,
    asking: &str,
) -> Option<String> {
    if let Some(other) = switching_into.get(id).filter(|name| *name != asking) {
        return Some(other.clone());
    }
    agents
        .values()
        .find(|a| a.name != asking && a.conversation_id().as_deref() == Some(id))
        .map(|a| a.name.clone())
}

impl AppState {
    /// Reserve conversation `id` for `asking`: Err with the other agent's name when another agent is
    /// in it or is being moved into it. The caller removes the reservation from `switching_into`
    /// once its switch has ended; by then a successful switch has set the agent's own id.
    pub(crate) fn claim_conversation(&self, id: &str, asking: &Arc<Agent>) -> Result<(), String> {
        let mut claims = self.switching_into.lock().unwrap();
        if let Some(name) = conversation_holder(&claims, &self.agents.lock().unwrap(), id, &asking.name) {
            return Err(name);
        }
        claims.insert(id.to_string(), asking.name.clone());
        Ok(())
    }

    /// The agent an agent pane names for `target` (the pane's id, a mirror of it, or the agent's
    /// name), running or not: a restore keeps it unstarted until the login shell answers. Says
    /// nothing of whether it runs, so a caller that read `agent` first and found none never takes an
    /// agent starting in between for a pane that names none.
    pub(crate) fn pane_named_agent(&self, target: &str) -> Option<String> {
        let spaces = self.spaces.lock().unwrap();
        match wheel_proto::shown_pane(&spaces.spaces, target) {
            Some((_, PaneKind::Agent { agent, .. })) => Some(agent.clone()),
            _ => spaces.spaces.iter().find_map(|s| agent_panes(s).into_iter().find(|p| p.agent == target).map(|p| p.agent)),
        }
    }

    /// The agent `target` names: an agent pane's id, a mirror of one, or an agent name.
    pub(crate) fn resolve_agent(&self, target: &str) -> Result<AgentRef, String> {
        if let Some(found) = self.terminal_agent(target) {
            let found = found?;
            return Err(format!(
                "{} runs {} in a terminal, so Wheel has no transcript, queue or controls of it: `wheel agent send` and `wheel agent wait` reach it, and `wheel term read {}` shows its screen",
                found.pane,
                found.harness.title(),
                found.pane
            ));
        }
        let pane_agent = {
            let spaces = self.spaces.lock().unwrap();
            match wheel_proto::shown_pane(&spaces.spaces, target) {
                Some((pane, PaneKind::Agent { agent, .. })) => Some(Ok((pane.to_string(), agent.clone()))),
                Some((_, other)) => {
                    let kind = serde_json::to_value(other)
                        .ok()
                        .and_then(|v| v["kind"].as_str().map(str::to_owned))
                        .unwrap_or_default();
                    Some(Err(format!(
                        "{target} is not an agent pane; its kind is {kind}"
                    )))
                }
                None => None,
            }
        };
        if let Some(agent) = pane_agent {
            let (pane, agent) = agent?;
            return Ok(AgentRef {
                pane: Some(pane),
                agent: self.agent(&agent)?,
            });
        }
        let agent = self.agent(target)?;
        let pane = {
            let spaces = self.spaces.lock().unwrap();
            spaces
                .spaces
                .iter()
                .flat_map(agent_panes)
                .find(|p| p.agent == target)
                .map(|p| p.pane)
        };
        Ok(AgentRef { pane, agent })
    }

    /// Wait until the agent is `ready`, up to `timeout`. An agent that gave up never will be,
    /// so that is an error at once.
    pub async fn agent_wait(&self, target: &str, timeout: Duration) -> Result<AgentWaited, String> {
        let found = self.resolve_agent(target)?;
        let agent = found.agent;
        let pane = found.pane.unwrap_or_default();
        // Subscribed before the first look at the state, so a change in between is not missed.
        let mut global = self.global.subscribe();
        let deadline = tokio::time::Instant::now() + timeout;
        let state = loop {
            let state = agent.state();
            match &state {
                AgentState::Ready => break (state, true),
                AgentState::GaveUp { tries, message } => {
                    return Err(format!(
                        "agent {} gave up after {tries} tries and will not be ready: {message}",
                        agent.name
                    ))
                }
                _ => {}
            }
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            // Any message, or a lag that dropped some, is a reason to look at the state again.
            if tokio::time::timeout(left, global.recv()).await.is_err() {
                break (agent.state(), false);
            }
        };
        tracing::info!(%pane, agent = %agent.name, state = state.0.phase(), ready = state.1, "agent wait");
        Ok(AgentWaited {
            pane,
            agent: agent.name.clone(),
            state: state.0,
            ready: state.1,
        })
    }
}
