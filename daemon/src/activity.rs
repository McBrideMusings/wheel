//! The phone's Live Activity, one per session with an agent working or waiting on the person
//! (wheel-zpa4.2.9).
//!
//! The phone registers its push-to-start token (`activity_register` with no session) and, once an
//! activity runs, that activity's own token (`activity_register` with its session). When a session
//! gets its first running agent, wheeld starts the activity with the push-to-start token; every
//! change after that updates it through the activity's token; when the session's last agent goes
//! idle, wheeld ends it and forgets the token. A permission request rides in the content and lights
//! the screen, so the Dynamic Island opens with Deny and Allow; the phone answers with
//! `perm_answer` like any client.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::Notify;
use wheel_proto::{Node, PaneKind, PaneStatus, PermInfo, ServerMsg};

use crate::spaces::Spaces;

use crate::push::{deliver, Kind, Outcome};
use crate::server::AppState;
use crate::settings::PUSH_LIVE_ACTIVITY;

/// How long the follower waits after a change for the ones that come with it, so a burst of
/// events sends one push.
const SETTLE: Duration = Duration::from_millis(300);
/// The type name of the phone's `ActivityAttributes`, which a push-to-start names.
const ATTRIBUTES_TYPE: &str = "WheelActivityAttributes";
/// How long after a push Apple did not take the follower sends again, so an end that failed
/// still ends the activity when nothing else changes.
const RETRY: Duration = Duration::from_secs(30);

/// Wakes the follower when a phone registers a token.
#[derive(Default)]
pub struct Activity {
    poke: Notify,
}

impl AppState {
    /// A phone registered a Live Activity token: send what it should show now.
    pub(crate) fn activity_poke(&self) {
        self.activity.poke.notify_one();
    }
}

/// What one session's Live Activity shows. The phone decodes it as
/// `WheelActivityAttributes.ContentState`, so a field renamed here is renamed there.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Content {
    /// The session's name.
    pub name: String,
    pub agents: Vec<Row>,
    /// The first permission request waiting in the session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission: Option<Ask>,
}

/// One agent working or waiting.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Row {
    pub pane: String,
    /// The space's name.
    pub space: String,
    /// The pane's name: the one it was given, else the title its program set, else "Agent".
    pub name: String,
    /// The agent pane's harness (`claude`, `codex`), for its logo; none for a terminal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    /// `working` or `needs_you`.
    pub state: &'static str,
}

/// A permission request the island shows.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Ask {
    pub id: String,
    pub space: String,
    pub title: String,
    /// Deny and Allow answer it; a question the agent asked takes its own choices, in the app.
    pub answerable: bool,
}

/// Each session's content, for the sessions with an agent working or waiting, from the layout,
/// each pane's status and the permission requests waiting.
pub fn contents(
    spaces: &Spaces,
    status: &dyn Fn(&str) -> Option<PaneStatus>,
    perms: &[PermInfo],
) -> BTreeMap<String, Content> {
    let mut out = BTreeMap::new();
    for session in &spaces.sessions {
        let mut agents = Vec::new();
        let mut permission = None;
        for space in session.spaces.iter().filter_map(|id| spaces.spaces.iter().find(|s| &s.id == id)) {
            for tree in space.trees() {
                for (pane, name, title, kind) in leaves(tree) {
                    let state = match status(pane) {
                        Some(PaneStatus::Working { .. }) => "working",
                        Some(PaneStatus::NeedsYou { .. }) => "needs_you",
                        _ => continue,
                    };
                    let agent = match kind {
                        PaneKind::Agent { agent, .. } => Some(agent.as_str()),
                        _ => None,
                    };
                    if permission.is_none() {
                        permission = perms
                            .iter()
                            .find(|p| p.agent == pane || Some(p.agent.as_str()) == agent)
                            .map(|p| Ask {
                                id: p.id.clone(),
                                space: space.name.clone(),
                                title: p.title.clone(),
                                answerable: p.options.iter().any(|o| o.kind == "allow_once")
                                    && p.options.iter().any(|o| o.kind == "reject_once"),
                            });
                    }
                    agents.push(Row {
                        pane: pane.to_string(),
                        space: space.name.clone(),
                        name: name.or(title).filter(|n| !n.is_empty()).unwrap_or("Agent").to_string(),
                        harness: match kind {
                            PaneKind::Agent { harness, .. } => Some(harness.clone()),
                            _ => None,
                        },
                        state,
                    });
                }
            }
        }
        if !agents.is_empty() {
            out.insert(session.id.clone(), Content { name: session.name.clone(), agents, permission });
        }
    }
    out
}

/// Every pane under `node`: its id, given name, program's title and kind.
fn leaves(node: &Node) -> Vec<(&str, Option<&str>, Option<&str>, &PaneKind)> {
    match node {
        Node::Pane { id, name, title, kind, .. } => vec![(id.as_str(), name.as_deref(), title.as_deref(), kind)],
        Node::Split { a, b, .. } => {
            let mut all = leaves(a);
            all.extend(leaves(b));
            all
        }
    }
}

/// What to send one activity, and whether it lights the screen.
#[derive(Debug, PartialEq)]
pub enum Send<'a> {
    Start(&'a Content),
    /// `alert` when a permission request is new in it.
    Update(&'a Content, bool),
    End,
}

/// The request body Apple takes for `send` to the activity of `session` on wheeld `server`, at
/// `now` (seconds since 1970).
pub fn payload(send: &Send, server: &str, session: &str, now: u64) -> String {
    let alert = |c: &Content| match &c.permission {
        Some(p) => serde_json::json!({"title": format!("{} needs you", p.space), "body": p.title}),
        None => serde_json::json!({"title": c.name, "body": summary(c)}),
    };
    let aps = match send {
        Send::Start(content) => serde_json::json!({
            "timestamp": now,
            "event": "start",
            "content-state": content,
            "attributes-type": ATTRIBUTES_TYPE,
            "attributes": {"server": server, "session": session},
            "alert": alert(content),
        }),
        Send::Update(content, lit) => {
            let mut aps = serde_json::json!({"timestamp": now, "event": "update", "content-state": content});
            if *lit {
                aps["alert"] = alert(content);
            }
            aps
        }
        Send::End => serde_json::json!({
            "timestamp": now,
            "event": "end",
            "content-state": {"name": "", "agents": []},
            "dismissal-date": now,
        }),
    };
    serde_json::json!({"aps": aps}).to_string()
}

/// "2 agents working, 1 waiting".
fn summary(c: &Content) -> String {
    let waiting = c.agents.iter().filter(|a| a.state == "needs_you").count();
    let working = c.agents.len() - waiting;
    let count = |n: usize, what: &str| format!("{n} {}{what}", if n == 1 { "agent " } else { "agents " });
    match (working, waiting) {
        (w, 0) => count(w, "working"),
        (0, n) => count(n, "waiting"),
        (w, n) => format!("{}, {n} waiting", count(w, "working")),
    }
}

/// What the follower last sent each device's activities.
#[derive(Default)]
struct Book {
    /// The content each session's activity last got, by device and session.
    sent: HashMap<(String, String), Content>,
    /// The sessions a push-to-start went out for whose activity has not registered its token yet.
    starting: HashSet<(String, String)>,
}

impl AppState {
    /// Send each activity what changed. True when a push failed and should be tried again.
    async fn activity_sync(&self, book: &mut Book) -> bool {
        let devices = self.devices.activity_tokens();
        if devices.is_empty() {
            return false;
        }
        let Ok(config) = self.push_config() else { return false };
        let jwt = match self.push_jwt(&config) {
            Ok(jwt) => jwt,
            Err(why) => {
                tracing::warn!(%why, "live activity not sent");
                return false;
            }
        };
        // Turned off, every running activity ends and none starts.
        let now = if self.setting(PUSH_LIVE_ACTIVITY, None).is_ok_and(|v| v == "true") {
            let spaces = self.spaces();
            let perms = self.perms.list();
            let book = self.statuses.lock().unwrap();
            contents(&spaces, &|p| book.pane(p).cloned(), &perms)
        } else {
            BTreeMap::new()
        };
        let mut retry = false;
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        for (device, start, running) in devices {
            let mut plan: Vec<(String, Send, String)> = Vec::new();
            for (session, content) in &now {
                let key = (device.clone(), session.clone());
                match running.get(session) {
                    Some(token) => {
                        book.starting.remove(&key);
                        let last = book.sent.get(&key);
                        if last == Some(content) {
                            continue;
                        }
                        let lit = content.permission.as_ref().is_some_and(|p| {
                            last.and_then(|l| l.permission.as_ref()).map(|l| &l.id) != Some(&p.id)
                        });
                        plan.push((session.clone(), Send::Update(content, lit), token.clone()));
                    }
                    None if book.starting.contains(&key) => {}
                    None => {
                        if let Some(token) = &start {
                            plan.push((session.clone(), Send::Start(content), token.clone()));
                        }
                    }
                }
            }
            for (session, token) in &running {
                if !now.contains_key(session) {
                    plan.push((session.clone(), Send::End, token.clone()));
                }
            }
            for (session, send, token) in plan {
                let key = (device.clone(), session.clone());
                let body = payload(&send, self.server_id(), &session, secs);
                let urgent = !matches!(send, Send::Update(_, false));
                let event = match send {
                    Send::Start(_) => "start",
                    Send::Update(..) => "update",
                    Send::End => "end",
                };
                match deliver(&config, &jwt, &token, &body, None, Kind::Activity { urgent }).await {
                    Outcome::Sent => {
                        tracing::info!(%device, %session, event, "live activity sent");
                        match send {
                            Send::Start(c) => {
                                book.starting.insert(key.clone());
                                book.sent.insert(key, c.clone());
                            }
                            Send::Update(c, _) => {
                                book.sent.insert(key, c.clone());
                            }
                            Send::End => {
                                book.sent.remove(&key);
                                self.devices.set_activity_token(&device, Some(&session), None);
                            }
                        }
                    }
                    Outcome::DeadToken(reason) => {
                        tracing::warn!(%device, %session, event, %reason, "live activity token refused; forgotten");
                        let which = if matches!(send, Send::Start(_)) { None } else { Some(session.as_str()) };
                        self.devices.set_activity_token(&device, which, None);
                        book.sent.remove(&key);
                    }
                    Outcome::Failed(why) => {
                        tracing::warn!(%device, %session, event, %why, "live activity not sent; trying again");
                        retry = true;
                    }
                }
            }
        }
        // A session that stopped before its activity said its token ends once the token arrives.
        book.starting.retain(|(_, session)| now.contains_key(session));
        retry
    }
}

/// Follow every change a Live Activity shows, and send each session's activity what changed.
pub(crate) fn follow(state: Arc<AppState>) {
    let mut events = state.global.subscribe();
    tokio::spawn(async move {
        let mut book = Book::default();
        let mut retry = false;
        loop {
            tokio::select! {
                () = tokio::time::sleep(RETRY), if retry => {}
                event = events.recv() => match event {
                    Ok(ServerMsg::StatusChanged { .. }
                    | ServerMsg::Spaces { .. }
                    | ServerMsg::PermRequested { .. }
                    | ServerMsg::PermResolved { .. }) => {}
                    Ok(_) => continue,
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return,
                },
                () = state.activity.poke.notified() => {}
            }
            tokio::time::sleep(SETTLE).await;
            while events.try_recv().is_ok() {}
            retry = state.activity_sync(&mut book).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use wheel_proto::{PermOption, PermWhy, SessionInfo, SpaceInfo};

    fn agent_pane(id: &str, name: Option<&str>) -> Node {
        serde_json::from_value(serde_json::json!({
            "node": "pane", "id": id, "kind": "agent", "agent": format!("w{id}"), "harness": "claude",
            "pane_name": name,
        }))
        .unwrap()
    }

    fn layout() -> Spaces {
        let space = |id: &str, name: &str, root: Node| -> SpaceInfo {
            serde_json::from_value(serde_json::json!({"id": id, "name": name, "cwd": "/", "root": root})).unwrap()
        };
        let split = |a: Node, b: Node| -> Node {
            serde_json::from_value(serde_json::json!({"node": "split", "id": "x1", "axis": "horizontal", "ratio": 0.5, "a": a, "b": b})).unwrap()
        };
        Spaces {
            spaces: vec![
                space("s1", "wheel", split(agent_pane("p1", Some("Review")), agent_pane("p2", None))),
                space("s2", "notes", agent_pane("p3", None)),
            ],
            sessions: vec![
                SessionInfo { id: "n1".into(), name: "Work".into(), spaces: vec!["s1".into()] },
                SessionInfo { id: "n2".into(), name: "Home".into(), spaces: vec!["s2".into()] },
            ],
        }
    }

    fn perm(agent: &str, kinds: &[&str]) -> PermInfo {
        PermInfo {
            id: "q1".into(),
            agent: agent.into(),
            title: "Bash: rm -rf build".into(),
            options: kinds
                .iter()
                .map(|k| PermOption { id: k.to_string(), name: k.to_string(), kind: k.to_string(), description: None })
                .collect(),
            tool_call: None,
            why: PermWhy::default(),
        }
    }

    #[test]
    fn a_session_shows_only_while_an_agent_works_or_waits() {
        let spaces = layout();
        let idle = contents(&spaces, &|_| Some(PaneStatus::Idle), &[]);
        assert!(idle.is_empty());
        let busy = contents(&spaces, &|p| (p == "p2").then_some(PaneStatus::Working { progress: None, note: None, phase: None }), &[]);
        assert_eq!(busy.keys().collect::<Vec<_>>(), vec!["n1"]);
        let work = &busy["n1"];
        assert_eq!(work.name, "Work");
        assert_eq!(work.agents.len(), 1);
        assert_eq!(work.agents[0].space, "wheel");
        assert_eq!(work.agents[0].name, "Agent");
        assert_eq!(work.agents[0].harness.as_deref(), Some("claude"));
        assert_eq!(work.agents[0].state, "working");
    }

    #[test]
    fn a_waiting_request_rides_in_its_session_and_says_whether_allow_answers_it() {
        let spaces = layout();
        let status = |p: &str| match p {
            "p1" => Some(PaneStatus::NeedsYou { waiting: 1, reason: None }),
            "p3" => Some(PaneStatus::Working { progress: None, note: None, phase: None }),
            _ => None,
        };
        let all = contents(&spaces, &status, &[perm("wp1", &["allow_once", "reject_once"])]);
        let ask = all["n1"].permission.as_ref().unwrap();
        assert_eq!((ask.id.as_str(), ask.space.as_str(), ask.answerable), ("q1", "wheel", true));
        assert_eq!(all["n1"].agents[0].name, "Review");
        assert_eq!(all["n1"].agents[0].state, "needs_you");
        assert!(all["n2"].permission.is_none());
        let question = contents(&spaces, &status, &[perm("wp1", &["answer"])]);
        assert!(!question["n1"].permission.as_ref().unwrap().answerable);
    }

    #[test]
    fn a_start_names_the_attributes_and_an_end_dismisses_at_once() {
        let spaces = layout();
        let all = contents(&spaces, &|p| (p == "p3").then_some(PaneStatus::Working { progress: None, note: None, phase: None }), &[]);
        let start: serde_json::Value = serde_json::from_str(&payload(&Send::Start(&all["n2"]), "h1", "n2", 99)).unwrap();
        assert_eq!(start["aps"]["event"], "start");
        assert_eq!(start["aps"]["attributes-type"], ATTRIBUTES_TYPE);
        assert_eq!(start["aps"]["attributes"], serde_json::json!({"server": "h1", "session": "n2"}));
        assert_eq!(start["aps"]["content-state"]["agents"][0]["space"], "notes");
        assert_eq!(start["aps"]["alert"]["body"], "1 agent working");
        let quiet: serde_json::Value = serde_json::from_str(&payload(&Send::Update(&all["n2"], false), "h1", "n2", 99)).unwrap();
        assert!(quiet["aps"].get("alert").is_none());
        let end: serde_json::Value = serde_json::from_str(&payload(&Send::End, "h1", "n2", 99)).unwrap();
        assert_eq!((end["aps"]["event"].as_str(), end["aps"]["dismissal-date"].as_u64()), (Some("end"), Some(99)));
    }
}
