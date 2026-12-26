//! An agent pane's footer and the usage strip filled by a plugin (ADR-0035): a `[[pane]]` with
//! `items = "<plugin>.<feed>"`, named by `chat.footer.artifact` or `strip.artifact`. wheeld reads
//! the feed with the place's context as its params and sends the document to clients, which draw
//! its items; wheeld never reads them.

use std::sync::{Arc, Weak};

use serde_json::{Value, json};
use tokio::sync::broadcast::{self, error::RecvError};
use wheel_proto::ServerMsg;

use crate::agent::Agent;
use crate::backends::Update;
use crate::server::AppState;

/// What one subscription was made with; a change to any of it starts the read again.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Read {
    pub address: String,
    /// The feed to read, or why the setting names none.
    pub feed: Result<String, String>,
    pub params: Value,
}

impl Read {
    pub fn new(source: Result<(String, String, String), String>, address: impl FnOnce(&str, &str) -> String, params: Value) -> Read {
        match source {
            Ok((plugin, entry, feed)) => Read { address: address(&plugin, &entry), feed: Ok(feed), params },
            Err(why) => Read { address: String::new(), feed: Err(why), params },
        }
    }
}

/// The running read, ended when dropped.
pub(crate) struct Following {
    read: Read,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Following {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl AppState {
    /// The plugin, pane and items feed the value `named` (`plugin:pane`) of `setting` names from
    /// `cwd`; none when it is empty, and why when it names no items pane.
    pub(crate) fn items_source(&self, cwd: &str, setting: &str, named: &str) -> Option<Result<(String, String, String), String>> {
        let named = named.trim();
        if named.is_empty() {
            return None;
        }
        let found = named.split_once(':').and_then(|(plugin, entry)| {
            let packages = crate::plugins::discover(Some(cwd), &self.machine_plugins());
            let pane = crate::plugins::resolve(&packages, plugin).ok()?.info.panes.iter().find(|p| p.id == entry)?;
            Some((plugin.to_owned(), entry.to_owned(), pane.items.clone()?))
        });
        Some(found.ok_or_else(|| format!("{setting} = {named}: no plugin pane with items by that name")))
    }
}

/// Keep `following` reading `read`, telling `publish` each document; none ends the read.
pub(crate) fn follow(state: &Weak<AppState>, following: &mut Option<Following>, read: Option<Read>, publish: impl Fn(Option<String>) + Send + 'static) {
    // A read that ended (a refused feed, a stopped backend) starts again on the next change.
    if following.as_ref().map(|f| &f.read) == read.as_ref() && !following.as_ref().is_some_and(|f| f.task.is_finished()) {
        return;
    }
    let was = following.take().is_some();
    let Some(read) = read else {
        if was {
            publish(None);
        }
        return;
    };
    let task = tokio::spawn(pump(state.clone(), read.clone(), publish));
    *following = Some(Following { read, task });
}

async fn pump(state: Weak<AppState>, read: Read, publish: impl Fn(Option<String>)) {
    let Some(state) = state.upgrade() else { return };
    let feed = match &read.feed {
        Ok(feed) => feed,
        Err(why) => {
            tracing::warn!(%why, "items setting names no feed");
            return publish(Some(failed(why)));
        }
    };
    let (subscription, value, _, mut rx) = match state.feed_subscribe(&read.address, feed, &read.params).await {
        Ok(subscribed) => subscribed,
        Err(why) => {
            tracing::warn!(address = %read.address, %feed, %why, "items feed refused");
            return publish(Some(failed(&why)));
        }
    };
    if let Some(value) = value {
        publish(Some(document(&read, &value)));
    }
    loop {
        match rx.recv().await {
            Ok(Update::Value(value) | Update::Stale(value)) => publish(Some(document(&read, &value))),
            Ok(Update::Patch(_)) | Err(RecvError::Lagged(_)) => {
                let (value, _, fresh) = subscription.resync();
                rx = fresh;
                publish(Some(document(&read, &value)));
            }
            Err(RecvError::Closed) => return,
        }
    }
}

fn failed(why: &str) -> String {
    json!({ "items": [{ "type": "text", "id": "error", "text": why, "color": "orange", "keep": true }] }).to_string()
}

/// A command feed's value arrives as `{value, error}`; a backend's arrives bare.
fn document(read: &Read, value: &Value) -> String {
    let wrapped = value.as_object().is_some_and(|o| o.contains_key("error") || o.contains_key("value")) && value.get("items").is_none();
    if !wrapped {
        return value.to_string();
    }
    match value.get("error").and_then(Value::as_str) {
        Some(why) => {
            tracing::warn!(address = %read.address, %why, "items feed failed");
            failed(why)
        }
        None => value.get("value").unwrap_or(&Value::Null).to_string(),
    }
}

/// Keep the footer of `agent`, in pane `pane`, filled from the plugin pane `chat.footer.artifact`
/// names, while it is wheeld's agent of that name.
async fn footer(state: Weak<AppState>, agent: Weak<Agent>, pane: String, mut rx: broadcast::Receiver<ServerMsg>) {
    let Some(name) = agent.upgrade().map(|a| a.name.clone()) else { return };
    let mut following = None;
    loop {
        {
            let (Some(app), Some(live)) = (state.upgrade(), agent.upgrade()) else { return };
            if !app.agent(&name).is_ok_and(|a| Arc::ptr_eq(&a, &live)) {
                return;
            }
            let read = footer_read(&app, &live, &pane);
            let agent = agent.clone();
            follow(&state, &mut following, read, move |items| {
                if let Some(agent) = agent.upgrade() {
                    agent.set_footer_items(items);
                }
            });
        }
        // Wait for a change to something this footer reads.
        loop {
            match rx.recv().await {
                Ok(ServerMsg::AgentFooter { agent, .. } | ServerMsg::AgentStateChanged { agent, .. }) if agent == name => break,
                Ok(ServerMsg::Settings { req: None, .. }) | Err(RecvError::Lagged(_)) => break,
                Ok(_) => {}
                Err(RecvError::Closed) => return,
            }
        }
    }
}

fn footer_read(state: &AppState, agent: &Agent, pane: &str) -> Option<Read> {
    let (space, _, dir) = state.space_of_pane(pane)?;
    let settings = state.settings_ls(Some(&space)).ok()?.1;
    let get = |key: &str| settings.iter().find(|s| s.key == key).map(|s| s.value.clone()).unwrap_or_default();
    // A command set for the zone takes it.
    if !get("chat.footer.command").is_empty() {
        return None;
    }
    let source = state.items_source(&dir, "chat.footer.artifact", &get("chat.footer.artifact"))?;
    let footer = agent.footer();
    Some(Read::new(source, |plugin, entry| wheel_proto::footer_address(pane, plugin, entry), json!({
        "pane": pane,
        "target": footer.directory,
        "harness": agent.harness().name(),
        "branch": footer.branch,
        "added": footer.added,
        "removed": footer.removed,
        "profile": footer.profile,
        "home": footer.home,
        "user_home": footer.user_home,
    })))
}

impl AppState {
    /// Fill agent `agent`'s footer from its plugin pane for as long as it runs in `pane`.
    pub(crate) fn watch_footer_items(&self, pane: &str, agent: &Arc<Agent>) {
        let rx = self.global.subscribe();
        tokio::spawn(footer(self.me.clone(), Arc::downgrade(agent), pane.to_owned(), rx));
    }
}
