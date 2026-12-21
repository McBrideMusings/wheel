//! A page asking for an agent chat: what `.wheel/prompt.js` sends when a prompt's agent button is
//! pressed, and the list of agents it draws a button for.
//!
//! The agents are the machine's own table (`agent.<name>.command`, the same list `wheel status`
//! prints), those whose program was found, so a page offers exactly the harnesses that can run on the
//! machine serving it. The chat opens as a new agent pane to the right of the pane that shows the
//! page, in that pane's folder, with the prompt as its first message.

use serde::Deserialize;
use serde_json::{json, Value};
use wheel_proto::{Dir, StartKind};

use crate::server::AppState;
use crate::spaces::StartOptions;

/// The body of `POST .wheel/agent`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PageAgent {
    /// The agent's name, one of `GET .wheel/agents`.
    pub agent: String,
    /// The chat's first message.
    pub prompt: String,
}

impl AppState {
    /// The agents whose program was found, as `[{name}]`.
    pub(crate) fn page_agents(&self) -> Value {
        let found: Vec<Value> = self
            .agent_table()
            .into_iter()
            .filter(|a| a.found)
            .map(|a| json!({ "name": a.name }))
            .collect();
        Value::Array(found)
    }

    /// Open agent `req.agent` in a new pane right of the pane that shows page `page`, started with
    /// `req.prompt`. Returns the new pane's id; a pane whose agent did not start is closed again.
    pub(crate) async fn page_agent(&self, page: &str, req: PageAgent) -> Result<String, String> {
        if req.prompt.trim().is_empty() {
            return Err("the prompt is empty".into());
        }
        if !self
            .agent_table()
            .iter()
            .any(|a| a.found && a.name == req.agent)
        {
            return Err(format!(
                "{:?} is not an agent whose program is found on this machine",
                req.agent
            ));
        }
        let host = self
            .page_host(page)
            .ok_or_else(|| format!("no pane in a space shows page {page}"))?;
        let (pane, _) = self.pane_split(&host, Some(Dir::Right), None)?;
        let started = async {
            let space = self.space_holding(&pane)?;
            self.pane_start(
                &space,
                Some(pane.clone()),
                StartKind::Agent,
                StartOptions {
                    message: Some(req.prompt),
                    agent: Some(req.agent),
                    ..StartOptions::default()
                },
            )
            .await
        }
        .await;
        match started {
            Ok(_) => Ok(pane),
            Err(why) => {
                let _ = self.pane_close(&pane);
                Err(why)
            }
        }
    }
}
