//! One connection to a wheeld, shared by every window of the app that shows that wheeld's
//! sessions (ADR-0057, 8B). Each subscriber is a small index `n`; a request it sends goes out with
//! `req` rewritten to `(n << 40) | req`, and the reply comes back to `n` alone with its own `req`.
//! A frame with no `req`, or with index 0 (the connection's own `status`), goes to every
//! subscriber. wheeld keeps some state per socket rather than per request, so those ops are
//! merged here: an agent stream and a feed stay attached while any subscriber holds them, a
//! process watch follows the latest subscriber that asked, and a render or window command goes to
//! the subscribers that offered to answer it.
use crate::daemon::Event;
use futures::channel::mpsc as fmpsc;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use wheel_proto::ServerMsg;

/// What a window answers a render of a pane it does not draw.
pub const NOT_SHOWN: &str = "not shown";

/// A request id's low bits: what the subscriber chose. The high bits name the subscriber.
const SHIFT: u32 = 40;
const MASK: u64 = (1 << SHIFT) - 1;

/// The subscriber a rewritten `req` belongs to, and the `req` it sent.
pub fn split(req: u64) -> (u32, u64) {
    ((req >> SHIFT) as u32, req & MASK)
}
pub fn join(n: u32, req: u64) -> u64 {
    (u64::from(n) << SHIFT) | (req & MASK)
}

/// What a subscriber's frame becomes on the way to wheeld.
#[derive(Debug, PartialEq)]
pub enum Outgoing {
    /// Send this text.
    Send(String),
    /// Send nothing: the merged state already says it.
    Hold,
    /// Send nothing and answer the subscriber with this frame.
    Answer(Box<ServerMsg>),
}

/// What one socket's lifetime holds per subscriber; a new socket starts empty, and each window
/// asks again after `Up`.
#[derive(Default)]
struct Held {
    /// Subscribers attached to each agent's stream.
    agents: HashMap<String, BTreeSet<u32>>,
    /// Subscribers that attached with no `req` while another already held the agent: wheeld
    /// replays the agent once more, and that replay is theirs alone.
    replays: HashMap<String, VecDeque<u32>>,
    /// Each feed's holders and the `req` each subscribed with, by wheeld's own key.
    feeds: HashMap<(String, String, String), BTreeMap<u32, Option<u64>>>,
    /// Who asked to watch which space's processes, oldest first; the last one is watched.
    procs: Vec<(u32, String)>,
    procs_sent: Option<String>,
    /// Subscribers that sent `render_offer` / `window_offer`.
    render_offered: BTreeSet<u32>,
    window_offered: BTreeSet<u32>,
    /// Subscribers that sent `feed_offer`, and each live feed's one window.
    feed_offered: BTreeSet<u32>,
    live: HashMap<u64, LiveFeed>,
    /// A `render_pane` or `inspect_pane` sent to several subscribers: who has not answered yet.
    renders: HashMap<u64, Render>,
    /// Subscribers that sized each term: wheeld keeps one size per term per socket, which
    /// `term_detach` lets go of.
    terms: HashMap<String, BTreeSet<u32>>,
}

/// A feed of a pane (ADR-0083), which one window sends.
struct LiveFeed {
    owner: u32,
    /// The windows still to ask while the owner has sent no picture.
    rest: Vec<u32>,
    pane: String,
    pictured: bool,
}

/// A render or inspect request waiting on the subscribers it was sent to.
#[derive(Debug)]
struct Render {
    left: BTreeSet<u32>,
    /// A `render_pane` no window has refused for good yet: its pane and `full`. When every window
    /// says it does not show the pane, one of them draws it alone in a window never shown.
    alone: Option<(String, bool)>,
}

#[derive(Default)]
pub struct Router {
    pub subscribers: BTreeMap<u32, fmpsc::UnboundedSender<Event>>,
    held: Held,
    /// The app's server directory, asked for a feed only after every window: it draws the pane
    /// alone, which would load a second copy of a page a window shows.
    directory: Option<u32>,
    /// Frames the router itself owes wheeld in answer to what it received ([`Router::take_back`]).
    back: Vec<String>,
    /// Events the router owes a subscriber ([`Router::take_tells`]).
    tells: Vec<(u32, Event)>,
}

impl Router {
    /// A new socket opened: what the last one held is gone.
    pub fn reset(&mut self) {
        self.held = Held::default();
        self.back.clear();
        self.tells.clear();
    }

    pub fn join(&mut self, n: u32, events: fmpsc::UnboundedSender<Event>) {
        self.subscribers.insert(n, events);
    }

    /// Subscriber `n` is the server directory's.
    pub fn join_directory(&mut self, n: u32, events: fmpsc::UnboundedSender<Event>) {
        self.directory = Some(n);
        self.join(n, events);
    }

    /// Subscriber `n` left. The frames that undo what only it held, for a live socket.
    pub fn leave(&mut self, n: u32) -> Vec<String> {
        self.subscribers.remove(&n);
        let held = &mut self.held;
        let mut out = vec![];
        for (agent, holders) in &mut held.agents {
            if holders.remove(&n) && holders.is_empty() {
                out.push(json!({"op": "agent_detach", "agent": agent}).to_string());
            }
        }
        held.agents.retain(|_, h| !h.is_empty());
        for q in held.replays.values_mut() {
            q.retain(|s| *s != n);
        }
        for ((pane, feed, params), holders) in &mut held.feeds {
            if holders.remove(&n).is_some() && holders.is_empty() {
                let params: Value = serde_json::from_str(params).unwrap_or(Value::Null);
                out.push(json!({"op": "feed_unsubscribe", "pane": pane, "feed": feed, "params": params}).to_string());
            }
        }
        held.feeds.retain(|_, h| !h.is_empty());
        held.procs.retain(|(s, _)| *s != n);
        for (term, holders) in &mut held.terms {
            if holders.remove(&n) && holders.is_empty() {
                out.push(json!({"op": "term_detach", "id": term}).to_string());
            }
        }
        held.terms.retain(|_, h| !h.is_empty());
        out.extend(self.procs_change());
        self.held.feed_offered.remove(&n);
        for feed in self.held.live.values_mut() {
            feed.rest.retain(|s| *s != n);
        }
        let closed: Vec<u64> = self.held.live.iter().filter(|(_, f)| f.owner == n).map(|(id, _)| *id).collect();
        for id in closed {
            self.held.live.remove(&id);
            out.push(crate::daemon::frame(&wheel_proto::ClientMsg::FeedEnded { id, message: "the window showing the pane closed".into() }));
        }
        self.held.render_offered.remove(&n);
        self.held.window_offered.remove(&n);
        // A render waiting on the one who left: its silence is a refusal.
        let ids: Vec<u64> = self.held.renders.keys().copied().collect();
        for id in ids {
            out.extend(self.refused(id, n, NOT_SHOWN));
        }
        out
    }

    /// Subscriber `n`'s events closed without a leave (a window dropped without shutting down): it
    /// leaves all the same, and the frames that undo what only it held wait in [`Router::take_back`].
    pub fn gone(&mut self, n: u32) {
        let undo = self.leave(n);
        self.back.extend(undo);
    }

    fn procs_change(&mut self) -> Option<String> {
        let now = self.held.procs.last().map(|(_, space)| space.clone());
        if now == self.held.procs_sent {
            return None;
        }
        self.held.procs_sent = now.clone();
        // hack: one space's processes stream per wheeld at a time, the latest window's; two windows
        // with Processes open on different spaces of one wheeld see only the newer one live. Upgrade
        // when wheeld keys procs_watch by window.
        Some(json!({"op": "procs_watch", "space": now}).to_string())
    }

    /// Subscriber `n` refused render `id` (or left): wheeld hears the refusal once every
    /// subscriber asked has refused. A `render_pane` every window refused as not shown goes on to
    /// one window, which draws the pane alone where nobody sees it ([`Event::DrawAlone`]).
    fn refused(&mut self, id: u64, n: u32, message: &str) -> Option<String> {
        let waiting = self.held.renders.get_mut(&id)?;
        if !waiting.left.remove(&n) || !waiting.left.is_empty() {
            return None;
        }
        let drawer = self.held.render_offered.iter().copied().find(|d| self.subscribers.get(d).is_some_and(|events| !events.is_closed()));
        if message == NOT_SHOWN
            && let (Some((pane, full)), Some(drawer)) = (waiting.alone.take(), drawer)
        {
            waiting.left.insert(drawer);
            self.tells.push((drawer, Event::DrawAlone { id, pane, full }));
            return None;
        }
        self.held.renders.remove(&id);
        Some(json!({"op": "render_refused", "id": id, "message": message}).to_string())
    }

    /// Feed `id`'s window sent a picture: it is the feed's from now on.
    pub fn pictured(&mut self, id: u64) {
        if let Some(feed) = self.held.live.get_mut(&id) {
            feed.pictured = true;
        }
    }

    /// A subscriber answered render `id` with its bytes, over HTTP: nobody else answers it.
    pub fn answered(&mut self, id: u64) {
        self.held.renders.remove(&id);
    }

    /// The events owed to subscribers: a render handed to one of them.
    pub fn take_tells(&mut self) -> Vec<(u32, Event)> {
        std::mem::take(&mut self.tells)
    }

    /// Subscriber `n` sends `text`.
    pub fn outgoing(&mut self, n: u32, text: &str) -> Outgoing {
        let Ok(Value::Object(mut frame)) = serde_json::from_str::<Value>(text) else { return Outgoing::Send(text.to_owned()) };
        let op = frame.get("op").and_then(Value::as_str).unwrap_or_default().to_owned();
        let req = frame.get("req").and_then(Value::as_u64);
        let s = |frame: &serde_json::Map<String, Value>, k: &str| frame.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        let held = &mut self.held;
        match op.as_str() {
            "agent_attach" => {
                let holders = held.agents.entry(s(&frame, "agent")).or_default();
                // wheeld keeps one stream per agent per socket and would restart it, replaying to
                // every holder; this subscriber already hears it.
                if req.is_none() && holders.contains(&n) {
                    return Outgoing::Hold;
                }
                if req.is_none() && !holders.is_empty() {
                    held.replays.entry(s(&frame, "agent")).or_default().push_back(n);
                }
                holders.insert(n);
            }
            "agent_detach" => {
                let agent = s(&frame, "agent");
                let Some(holders) = held.agents.get_mut(&agent) else { return Outgoing::Hold };
                holders.remove(&n);
                if !holders.is_empty() {
                    return Outgoing::Hold;
                }
                held.agents.remove(&agent);
            }
            "feed_subscribe" => {
                let key = feed_key(&frame);
                held.feeds.entry(key).or_default().insert(n, req);
            }
            "feed_unsubscribe" => {
                let key = feed_key(&frame);
                let Some(holders) = held.feeds.get_mut(&key) else { return answer_ok(n, req) };
                holders.remove(&n);
                if !holders.is_empty() {
                    return answer_ok(n, req);
                }
                held.feeds.remove(&key);
            }
            "procs_watch" => {
                held.procs.retain(|(s, _)| *s != n);
                if let Some(space) = frame.get("space").and_then(Value::as_str) {
                    held.procs.push((n, space.to_owned()));
                }
                return match self.procs_change() {
                    Some(text) if req.is_none() => Outgoing::Send(text),
                    Some(text) => {
                        let mut v: Value = serde_json::from_str(&text).expect("json");
                        v["req"] = json!(join(n, req.unwrap_or_default()));
                        Outgoing::Send(v.to_string())
                    }
                    None => answer_ok(n, req),
                };
            }
            "feed_offer" => {
                held.feed_offered.insert(n);
            }
            // A window that cannot show the pane hands the feed to the next, before any picture.
            "feed_ended" => {
                let id = frame.get("id").and_then(Value::as_u64).unwrap_or_default();
                let Some(feed) = held.live.get_mut(&id) else { return Outgoing::Hold };
                if feed.owner != n {
                    return Outgoing::Hold;
                }
                if !feed.pictured && !feed.rest.is_empty() {
                    feed.owner = feed.rest.remove(0);
                    let start = ServerMsg::FeedStart { id, pane: feed.pane.clone() };
                    self.tells.push((feed.owner, Event::Message(Box::new(start))));
                    return Outgoing::Hold;
                }
                held.live.remove(&id);
            }
            "render_offer" => {
                held.render_offered.insert(n);
            }
            "window_offer" => {
                held.window_offered.insert(n);
            }
            // One size per term per socket: the last window that sized it to let go detaches it.
            "term_resize" => {
                held.terms.entry(s(&frame, "id")).or_default().insert(n);
            }
            "term_detach" => {
                let term = s(&frame, "id");
                let Some(holders) = held.terms.get_mut(&term) else { return Outgoing::Hold };
                holders.remove(&n);
                if !holders.is_empty() {
                    return Outgoing::Hold;
                }
                held.terms.remove(&term);
            }
            "render_refused" => {
                let id = frame.get("id").and_then(Value::as_u64).unwrap_or_default();
                if held.renders.contains_key(&id) {
                    let message = s(&frame, "message");
                    return self.refused(id, n, &message).map_or(Outgoing::Hold, Outgoing::Send);
                }
            }
            "inspected" => {
                if let Some(id) = frame.get("id").and_then(Value::as_u64) {
                    held.renders.remove(&id);
                }
            }
            _ => {}
        }
        match req {
            Some(r) if n > 0 => {
                frame.insert("req".into(), json!(join(n, r)));
                Outgoing::Send(Value::Object(frame).to_string())
            }
            _ => Outgoing::Send(text.to_owned()),
        }
    }

    /// The frames to send wheeld that no subscriber sent: answers the router gave on their behalf.
    pub fn take_back(&mut self) -> Vec<String> {
        std::mem::take(&mut self.back)
    }

    /// The subscribers a frame from wheeld goes to, each with the frame it gets. `raw` is the
    /// frame's text, read for its `req`.
    pub fn incoming(&mut self, message: ServerMsg, raw: &str) -> Vec<(u32, ServerMsg)> {
        let everyone = || self.subscribers.keys().copied().collect::<Vec<_>>();
        let to = |ns: Vec<u32>, m: ServerMsg| ns.into_iter().map(|n| (n, m.clone())).collect::<Vec<_>>();
        match &message {
            ServerMsg::WindowRequest { id, .. } => {
                // One app answers a window command once: the first window that offered and is still
                // listening. With none, wheeld hears so now rather than waiting out its timeout.
                let n = self.held.window_offered.iter().copied().find(|n| self.subscribers.get(n).is_some_and(|events| !events.is_closed()));
                if let Some(n) = n {
                    return vec![(n, message)];
                }
                let error = "no window of this app is open".to_owned();
                self.back.push(crate::daemon::frame(&wheel_proto::ClientMsg::WindowAnswer { id: *id, data: None, error: Some(error) }));
                return vec![];
            }
            // Exactly one window acts: asking each would click twice where two hold the page. The
            // window holding the page may be another one, so nothing is waited on here: whichever
            // runs it answers wheeld, and a window leaving refuses nothing.
            ServerMsg::InspectPane { id, pane, action, arg } => {
                let Some(n) = self.held.render_offered.iter().copied().find(|n| self.subscribers.get(n).is_some_and(|events| !events.is_closed())) else {
                    return vec![];
                };
                self.tells.push((n, Event::Inspect { id: *id, pane: pane.clone(), action: action.clone(), arg: arg.clone() }));
                return vec![];
            }
            ServerMsg::RenderPane { id, pane, full } => {
                let asked: BTreeSet<u32> = self.held.render_offered.iter().copied().filter(|n| self.subscribers.contains_key(n)).collect();
                if asked.is_empty() {
                    return vec![];
                }
                self.held.renders.insert(*id, Render { left: asked.clone(), alone: Some((pane.clone(), *full)) });
                return to(asked.into_iter().collect(), message);
            }
            ServerMsg::FeedStart { id, pane } => {
                let mut rest: Vec<u32> = self.held.feed_offered.iter().copied().filter(|n| self.subscribers.get(n).is_some_and(|events| !events.is_closed())).collect();
                rest.sort_by_key(|n| self.directory == Some(*n));
                if rest.is_empty() {
                    self.back.push(crate::daemon::frame(&wheel_proto::ClientMsg::FeedEnded { id: *id, message: "no window of this app is open".into() }));
                    return vec![];
                }
                let owner = rest.remove(0);
                self.held.live.insert(*id, LiveFeed { owner, rest, pane: pane.clone(), pictured: false });
                return vec![(owner, message)];
            }
            ServerMsg::FeedStop { id } => {
                return self.held.live.remove(id).map(|feed| (feed.owner, message)).into_iter().collect();
            }
            ServerMsg::FeedInput { id, input, .. } => {
                if let Some(feed) = self.held.live.get(id) {
                    return vec![(feed.owner, message)];
                }
                let error = Some("the pane is not being fed".to_owned());
                self.back.push(crate::daemon::frame(&wheel_proto::ClientMsg::FeedInputDone { id: *id, input: *input, error }));
                return vec![];
            }
            ServerMsg::Agent { agent, .. } => {
                let holders = self.held.agents.get(agent).map(|h| h.iter().copied().collect()).unwrap_or_default();
                return to(holders, message);
            }
            ServerMsg::AgentAttached { req: None, agent, .. } => {
                if let Some(n) = self.held.replays.get_mut(agent).and_then(VecDeque::pop_front) {
                    return vec![(n, message)];
                }
                let holders = self.held.agents.get(agent).map(|h| h.iter().copied().collect()).unwrap_or_default();
                return to(holders, message);
            }
            ServerMsg::FeedUpdate { pane, feed, params, .. } => {
                let key = (pane.clone(), feed.clone(), params_key(params));
                let Some(holders) = self.held.feeds.get(&key) else { return vec![] };
                let mut out = vec![];
                for (n, req) in holders.clone() {
                    let mut m = message.clone();
                    if let ServerMsg::FeedUpdate { req: r, .. } = &mut m {
                        *r = req;
                    }
                    out.push((n, m));
                }
                return out;
            }
            _ => {}
        }
        #[derive(serde::Deserialize)]
        struct Req {
            req: Option<u64>,
        }
        let req = serde_json::from_str::<Req>(raw).ok().and_then(|r| r.req);
        match req.map(split) {
            Some((n, r)) if n > 0 => {
                let mut v = serde_json::to_value(&message).expect("a ServerMsg serializes");
                v["req"] = json!(r);
                match serde_json::from_value(v) {
                    Ok(m) => vec![(n, m)],
                    Err(_) => vec![(n, message)],
                }
            }
            Some((_, r)) => {
                let mut v = serde_json::to_value(&message).expect("a ServerMsg serializes");
                v["req"] = json!(r);
                let m: ServerMsg = serde_json::from_value(v).unwrap_or(message);
                to(everyone(), m)
            }
            None => to(everyone(), message),
        }
    }
}

fn feed_key(frame: &serde_json::Map<String, Value>) -> (String, String, String) {
    let s = |k: &str| frame.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
    (s("pane"), s("feed"), params_key(frame.get("params").unwrap_or(&Value::Null)))
}

/// A feed's params as wheeld keys them: JSON text with every object's keys sorted. This crate's
/// serde_json keeps insertion order (`preserve_order`), and wheeld's echo of the params comes back
/// sorted, so the order a script wrote them in never reaches the key.
fn params_key(params: &Value) -> String {
    fn sorted(v: &Value) -> Value {
        match v {
            Value::Object(m) => {
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort();
                Value::Object(keys.into_iter().map(|k| (k.clone(), sorted(&m[k]))).collect())
            }
            Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    sorted(params).to_string()
}

fn answer_ok(_n: u32, req: Option<u64>) -> Outgoing {
    match req {
        Some(req) => Outgoing::Answer(Box::new(ServerMsg::Ok { req })),
        None => Outgoing::Hold,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn router(n: u32) -> (Router, Vec<fmpsc::UnboundedReceiver<Event>>) {
        let mut r = Router::default();
        let mut rx = vec![];
        for i in 1..=n {
            let (s, x) = fmpsc::unbounded();
            r.join(i, s);
            rx.push(x);
        }
        (r, rx)
    }
    fn sent(o: Outgoing) -> Value {
        match o {
            Outgoing::Send(t) => serde_json::from_str(&t).unwrap(),
            other => panic!("not sent: {other:?}"),
        }
    }
    fn msg(v: Value) -> (ServerMsg, String) {
        (serde_json::from_value(v.clone()).unwrap(), v.to_string())
    }

    #[test]
    fn a_reply_goes_to_the_window_that_asked_with_its_own_req() {
        let (mut r, _rx) = router(2);
        let out = sent(r.outgoing(2, r#"{"op":"settings_ls","req":7}"#));
        assert_eq!(out["req"], json!(join(2, 7)));
        let (m, raw) = msg(json!({"ev":"ok","req": join(2, 7)}));
        assert_eq!(r.incoming(m, &raw), vec![(2, ServerMsg::Ok { req: 7 })]);
        // Index 0 is the connection's own status: every window gets it, req restored.
        let (m, raw) = msg(json!({"ev":"ok","req": 1}));
        assert_eq!(r.incoming(m, &raw), vec![(1, ServerMsg::Ok { req: 1 }), (2, ServerMsg::Ok { req: 1 })]);
    }

    #[test]
    fn an_agent_detaches_only_when_its_last_window_lets_go_and_a_second_attach_replays_to_it_alone() {
        let (mut r, _rx) = router(2);
        sent(r.outgoing(1, r#"{"op":"agent_attach","agent":"a"}"#));
        sent(r.outgoing(2, r#"{"op":"agent_attach","agent":"a"}"#));
        let (m, raw) = msg(json!({"ev":"agent_attached","agent":"a","now":0,"state":{"phase":"ready"},"events":[]}));
        let to: Vec<u32> = r.incoming(m, &raw).into_iter().map(|(n, _)| n).collect();
        assert_eq!(to, [2], "the replay is the second window's");
        let (m, raw) = msg(json!({"ev":"agent","agent":"a","event":{"kind":"text","text":"x"}}));
        assert_eq!(r.incoming(m, &raw).len(), 2);
        assert_eq!(r.outgoing(1, r#"{"op":"agent_detach","agent":"a"}"#), Outgoing::Hold);
        assert_eq!(r.leave(2), vec![json!({"op":"agent_detach","agent":"a"}).to_string()]);
    }

    #[test]
    fn a_window_attaching_an_agent_it_already_holds_sends_nothing() {
        let (mut r, _rx) = router(2);
        sent(r.outgoing(1, r#"{"op":"agent_attach","agent":"a"}"#));
        sent(r.outgoing(2, r#"{"op":"agent_attach","agent":"a"}"#));
        assert_eq!(r.outgoing(1, r#"{"op":"agent_attach","agent":"a"}"#), Outgoing::Hold);
        assert_eq!(r.outgoing(2, r#"{"op":"agent_attach","agent":"a"}"#), Outgoing::Hold);
        // Only the second window's first attach is owed a replay of its own.
        assert_eq!(r.held.replays["a"], [2]);
        // Once it lets go, attaching again is a first attach.
        assert_eq!(r.outgoing(1, r#"{"op":"agent_detach","agent":"a"}"#), Outgoing::Hold);
        sent(r.outgoing(1, r#"{"op":"agent_attach","agent":"a"}"#));
    }

    #[test]
    fn a_feed_is_subscribed_once_and_each_holder_hears_it_with_its_req() {
        let (mut r, _rx) = router(2);
        let f = |req| format!(r#"{{"op":"feed_subscribe","req":{req},"pane":"p","feed":"q","params":{{"dir":"/d"}}}}"#);
        sent(r.outgoing(1, &f(5)));
        sent(r.outgoing(2, &f(9)));
        let (m, raw) = msg(json!({"ev":"feed_update","req": join(2, 9),"pane":"p","feed":"q","params":{"dir":"/d"},"value":1}));
        let reqs: Vec<(u32, Option<u64>)> = r.incoming(m, &raw).into_iter().map(|(n, m)| (n, match m { ServerMsg::FeedUpdate { req, .. } => req, _ => None })).collect();
        assert_eq!(reqs, [(1, Some(5)), (2, Some(9))]);
        let un = r#"{"op":"feed_unsubscribe","pane":"p","feed":"q","params":{"dir":"/d"}}"#;
        assert_eq!(r.outgoing(1, un), Outgoing::Hold);
        assert_eq!(sent(r.outgoing(2, un))["op"], "feed_unsubscribe");
    }

    #[test]
    fn a_feed_whose_params_wheeld_echoes_in_another_key_order_reaches_its_holder() {
        let (mut r, _rx) = router(1);
        sent(r.outgoing(1, r#"{"op":"feed_subscribe","req":4,"pane":"p","feed":"q","params":{"view":"graph","dir":"/d","list":{"q":"","not":[]}}}"#));
        let (m, raw) = msg(json!({"ev":"feed_update","req": join(1, 4),"pane":"p","feed":"q","params":{"dir":"/d","list":{"not":[],"q":""},"view":"graph"},"value":1}));
        let reqs: Vec<(u32, Option<u64>)> = r.incoming(m, &raw).into_iter().map(|(n, m)| (n, match m { ServerMsg::FeedUpdate { req, .. } => req, _ => None })).collect();
        assert_eq!(reqs, [(1, Some(4))]);
        let un = r#"{"op":"feed_unsubscribe","pane":"p","feed":"q","params":{"list":{"not":[],"q":""},"dir":"/d","view":"graph"}}"#;
        assert_eq!(sent(r.outgoing(1, un))["op"], "feed_unsubscribe");
        assert!(r.held.feeds.is_empty());
    }

    #[test]
    fn the_latest_process_watch_wins_and_the_earlier_one_returns() {
        let (mut r, _rx) = router(2);
        assert_eq!(sent(r.outgoing(1, r#"{"op":"procs_watch","space":"s1"}"#))["space"], "s1");
        assert_eq!(sent(r.outgoing(2, r#"{"op":"procs_watch","space":"s2"}"#))["space"], "s2");
        assert_eq!(r.leave(2), vec![json!({"op":"procs_watch","space":"s1"}).to_string()]);
    }

    #[test]
    fn a_window_dropped_without_leaving_lets_go_of_what_only_it_held() {
        let (mut r, _rx) = router(2);
        sent(r.outgoing(2, r#"{"op":"agent_attach","agent":"a"}"#));
        sent(r.outgoing(2, r#"{"op":"feed_subscribe","req":3,"pane":"p","feed":"q","params":{}}"#));
        r.gone(2);
        assert!(!r.subscribers.contains_key(&2));
        let back: Vec<Value> = r.take_back().iter().map(|t| serde_json::from_str(t).unwrap()).collect();
        assert_eq!(back, [json!({"op":"agent_detach","agent":"a"}), json!({"op":"feed_unsubscribe","pane":"p","feed":"q","params":{}})]);
        // Frames owed on a socket that closed are not sent on the next one.
        sent(r.outgoing(1, r#"{"op":"agent_attach","agent":"b"}"#));
        r.gone(1);
        r.reset();
        assert!(r.take_back().is_empty());
    }

    #[test]
    fn a_render_is_refused_only_when_every_window_refused() {
        let (mut r, _rx) = router(2);
        sent(r.outgoing(1, r#"{"op":"render_offer","kind":"mac"}"#));
        sent(r.outgoing(2, r#"{"op":"render_offer","kind":"mac"}"#));
        let (m, raw) = msg(json!({"ev":"render_pane","id":4,"pane":"p"}));
        assert_eq!(r.incoming(m, &raw).len(), 2);
        assert_eq!(r.outgoing(1, r#"{"op":"render_refused","id":4,"message":"the view has no size"}"#), Outgoing::Hold);
        assert_eq!(sent(r.outgoing(2, r#"{"op":"render_refused","id":4,"message":"the view has no size"}"#))["id"], 4);
        assert!(r.take_tells().is_empty());
    }

    #[test]
    fn an_inspect_goes_to_one_window_and_any_windows_refusal_answers_it() {
        let (mut r, _rx) = router(2);
        sent(r.outgoing(1, r#"{"op":"render_offer","kind":"mac"}"#));
        sent(r.outgoing(2, r#"{"op":"render_offer","kind":"mac"}"#));
        let (m, raw) = msg(json!({"ev":"inspect_pane","id":5,"pane":"p","action":"eval","arg":"1"}));
        assert!(r.incoming(m, &raw).is_empty());
        let tells = r.take_tells();
        assert!(matches!(tells.as_slice(), [(1, Event::Inspect { id: 5, pane, action, .. })] if pane == "p" && action == "eval"), "{tells:?}");
        // A window leaving refuses nothing: the command may be running in another.
        assert!(r.leave(1).is_empty());
        // The page is window 2's: its refusal is wheeld's answer though window 1 was asked.
        assert_eq!(sent(r.outgoing(2, r#"{"op":"render_refused","id":5,"message":"boom"}"#))["message"], "boom");
        assert!(r.held.renders.is_empty());
    }

    #[test]
    fn a_pane_no_window_shows_is_drawn_alone_by_one_window_whose_answer_reaches_wheeld() {
        let (mut r, _rx) = router(2);
        sent(r.outgoing(1, r#"{"op":"render_offer","kind":"mac"}"#));
        sent(r.outgoing(2, r#"{"op":"render_offer","kind":"mac"}"#));
        let (m, raw) = msg(json!({"ev":"render_pane","id":4,"pane":"p","full":true}));
        assert_eq!(r.incoming(m, &raw).len(), 2);
        assert_eq!(r.outgoing(2, r#"{"op":"render_refused","id":4,"message":"not shown"}"#), Outgoing::Hold);
        assert_eq!(r.outgoing(1, r#"{"op":"render_refused","id":4,"message":"not shown"}"#), Outgoing::Hold);
        let tells = r.take_tells();
        assert!(matches!(tells.as_slice(), [(1, Event::DrawAlone { id: 4, pane, full: true })] if pane == "p"), "{tells:?}");
        // The drawer's refusal is wheeld's answer; it is handed on no further.
        assert_eq!(sent(r.outgoing(1, r#"{"op":"render_refused","id":4,"message":"not shown"}"#))["id"], 4);
        assert!(r.take_tells().is_empty());
        // A drawer that answers (its bytes over HTTP) ends the request.
        let (m, raw) = msg(json!({"ev":"render_pane","id":6,"pane":"p"}));
        r.incoming(m, &raw);
        r.outgoing(1, r#"{"op":"render_refused","id":6,"message":"not shown"}"#);
        r.outgoing(2, r#"{"op":"render_refused","id":6,"message":"not shown"}"#);
        assert_eq!(r.take_tells().len(), 1);
        r.answered(6);
        assert!(r.held.renders.is_empty());
    }

    #[test]
    fn a_drawer_that_leaves_refuses_and_a_window_leaving_last_hands_the_render_on() {
        let (mut r, _rx) = router(2);
        sent(r.outgoing(1, r#"{"op":"render_offer","kind":"mac"}"#));
        sent(r.outgoing(2, r#"{"op":"render_offer","kind":"mac"}"#));
        let (m, raw) = msg(json!({"ev":"render_pane","id":4,"pane":"p"}));
        r.incoming(m, &raw);
        r.outgoing(1, r#"{"op":"render_refused","id":4,"message":"not shown"}"#);
        // The last window asked leaves without answering: the one left draws it.
        assert!(r.leave(2).is_empty());
        assert!(matches!(r.take_tells().as_slice(), [(1, Event::DrawAlone { id: 4, .. })]));
        let refused: Vec<Value> = r.leave(1).iter().map(|t| serde_json::from_str(t).unwrap()).collect();
        assert_eq!(refused, [json!({"op":"render_refused","id":4,"message":"not shown"})]);
    }

    #[test]
    fn a_term_detaches_only_when_its_last_window_lets_go() {
        let (mut r, _rx) = router(2);
        let attach = r#"{"op":"term_resize","id":"t1","cols":80,"rows":24}"#;
        let detach = r#"{"op":"term_detach","id":"t1"}"#;
        sent(r.outgoing(1, attach));
        // A second size goes to wheeld: the last one asked wins.
        sent(r.outgoing(2, attach));
        assert_eq!(r.outgoing(2, detach), Outgoing::Hold);
        assert_eq!(sent(r.outgoing(1, detach))["op"], "term_detach");
        // A window that leaves holding a term no other holds detaches it.
        sent(r.outgoing(2, attach));
        sent(r.outgoing(1, attach));
        assert!(r.leave(1).is_empty());
        assert_eq!(r.leave(2), vec![json!({"op":"term_detach","id":"t1"}).to_string()]);
    }

    #[test]
    fn a_window_command_reaches_the_window_that_offered_and_its_answer_reaches_wheeld() {
        let (mut r, mut rx) = router(3);
        sent(r.outgoing(2, r#"{"op":"window_offer"}"#));
        sent(r.outgoing(3, r#"{"op":"window_offer"}"#));
        let (m, raw) = msg(json!({"ev":"window_request","id":1,"command":"ls"}));
        assert_eq!(r.incoming(m, &raw).into_iter().map(|(n, _)| n).collect::<Vec<_>>(), [2], "one window answers, never the menu bar");
        // The answer goes to wheeld as the window wrote it: wheeld matches it by `id`, not `req`.
        let answer = r#"{"op":"window_answer","id":1,"data":{"windows":[]}}"#;
        assert_eq!(r.outgoing(2, answer), Outgoing::Send(answer.to_owned()));
        assert!(r.take_back().is_empty());
        // The window that offered closed: the next one that offered answers.
        r.leave(2);
        let (m, raw) = msg(json!({"ev":"window_request","id":2,"command":"ls"}));
        assert_eq!(r.incoming(m, &raw).into_iter().map(|(n, _)| n).collect::<Vec<_>>(), [3]);
        // A window whose events went away without leaving is not asked either.
        drop(rx.remove(2));
        let (m, raw) = msg(json!({"ev":"window_request","id":3,"command":"ls"}));
        assert!(r.incoming(m, &raw).is_empty(), "the menu bar is not asked");
        let back: Vec<Value> = r.take_back().iter().map(|t| serde_json::from_str(t).unwrap()).collect();
        assert_eq!(back, [json!({"op":"window_answer","id":3,"error":"no window of this app is open"})]);
    }

    #[test]
    fn one_window_sends_a_feed_and_a_refusal_hands_it_on() {
        let (mut r, _rx) = router(2);
        for n in 1..=2 {
            sent(r.outgoing(n, r#"{"op":"feed_offer"}"#));
        }
        let (start, raw) = msg(json!({"ev":"feed_start","id":3,"pane":"p1"}));
        let to: Vec<u32> = r.incoming(start, &raw).into_iter().map(|(n, _)| n).collect();
        assert_eq!(to, [1]);
        assert_eq!(r.outgoing(1, r#"{"op":"feed_ended","id":3,"message":"not shown"}"#), Outgoing::Hold);
        let tells = r.take_tells();
        assert!(matches!(tells.as_slice(), [(2, Event::Message(_))]), "{tells:?}");
        r.pictured(3);
        let (input, raw) = msg(json!({"ev":"feed_input","id":3,"input":4,"events":[]}));
        assert_eq!(r.incoming(input, &raw).into_iter().map(|(n, _)| n).collect::<Vec<_>>(), [2]);
        assert_eq!(sent(r.outgoing(2, r#"{"op":"feed_input_done","id":3,"input":4}"#))["input"], 4);
        let undo = r.leave(2);
        assert!(undo.iter().any(|f| f.contains("feed_ended")), "{undo:?}");
    }

    #[test]
    fn a_feed_asks_every_window_before_the_directory_that_draws_alone() {
        let mut r = Router::default();
        let (directory, _directory) = fmpsc::unbounded();
        let (window, _window) = fmpsc::unbounded();
        r.join_directory(1, directory);
        r.join(2, window);
        for n in 1..=2 {
            sent(r.outgoing(n, r#"{"op":"render_offer","kind":"mac"}"#));
            sent(r.outgoing(n, r#"{"op":"feed_offer"}"#));
        }
        let (start, raw) = msg(json!({"ev":"feed_start","id":3,"pane":"p1"}));
        assert_eq!(r.incoming(start, &raw).into_iter().map(|(n, _)| n).collect::<Vec<_>>(), [2]);
        assert_eq!(r.outgoing(2, r#"{"op":"feed_ended","id":3,"message":"not shown"}"#), Outgoing::Hold);
        assert!(matches!(r.take_tells().as_slice(), [(1, Event::Message(_))]));
    }
}
