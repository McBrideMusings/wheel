//! A live feed of a pane (ADR-0083): JPEG pictures of it over one request, each labelled with
//! the time, the pointer and the held buttons and keys, and a request that sends it clicks and
//! keys. wheeld draws nothing and keeps no picture but the newest: the client that shows the pane
//! sends them (`PUT /feed-picture/<id>`) while someone watches, and stops when nobody does.
//! `/feed/<pane>` is the Mac's copy of the pane; `/feed/<pane>/phone` the iPhone's, watched only.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path as UrlPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use tokio::sync::{mpsc, oneshot, watch};
use wheel_proto::{FeedEvent, PaneKind, ServerMsg};

use crate::render::Side;
use crate::server::{Admitted, AppState, Caller, Listener};

/// The largest picture taken from a client.
const MAX_PICTURE: usize = 32 << 20;
/// How long a client has to send a feed's first picture.
const FIRST_PICTURE: Duration = Duration::from_secs(10);
/// How long a client has to say it applied input.
const INPUT_WAIT: Duration = Duration::from_secs(5);
/// How often a quiet feed looks whether its pane is still there.
const PANE_CHECK: Duration = Duration::from_secs(1);
/// The most events one input request carries.
const MAX_EVENTS: usize = 256;
const BOUNDARY: &str = "wheel-feed";
/// The target that is the app's whole window rather than one pane.
const APP: &str = "app";

#[derive(Clone)]
enum Latest {
    Waiting,
    /// One part of the stream, ready to write.
    Picture(Bytes),
    Ended(String),
}

struct Feed {
    id: u64,
    pane: String,
    side: Side,
    peer: SocketAddr,
    /// The paired device sending the pictures; None for a local client.
    device: Option<String>,
    out: mpsc::Sender<ServerMsg>,
    latest: watch::Sender<Latest>,
    watchers: AtomicU64,
    inputs: Mutex<HashMap<u64, oneshot::Sender<Option<String>>>>,
}

impl Feed {
    fn end(&self, why: &str) {
        self.latest.send_if_modified(|latest| {
            if matches!(latest, Latest::Ended(_)) {
                return false;
            }
            tracing::info!(pane = %self.pane, id = self.id, why, "feed ended");
            *latest = Latest::Ended(why.to_string());
            true
        });
        self.inputs.lock().unwrap().clear();
    }
}

struct Offer {
    side: Side,
    peer: SocketAddr,
    out: mpsc::Sender<ServerMsg>,
    device: Option<String>,
}

/// The connections that can send a feed, and the feeds being watched.
#[derive(Default)]
pub(crate) struct Feeds {
    next: AtomicU64,
    /// In connection order; the last is the newest.
    offered: Mutex<Vec<Offer>>,
    /// The feed of each watched pane, one per side.
    live: Mutex<HashMap<(String, Side), Arc<Feed>>>,
}

impl Feeds {
    pub(crate) fn offer(&self, side: Side, peer: SocketAddr, out: mpsc::Sender<ServerMsg>, device: Option<String>) {
        let mut offered = self.offered.lock().unwrap();
        offered.retain(|o| o.peer != peer);
        offered.push(Offer { side, peer, out, device });
    }

    /// A connection closed: it sends no feed any more.
    pub(crate) fn gone(&self, peer: SocketAddr) {
        self.offered.lock().unwrap().retain(|o| o.peer != peer);
        for feed in self.live.lock().unwrap().values().filter(|f| f.peer == peer) {
            feed.end("the app showing the pane disconnected");
        }
    }

    fn by_id(&self, id: u64) -> Option<Arc<Feed>> {
        self.live.lock().unwrap().values().find(|f| f.id == id).cloned()
    }

    /// The client on `peer` cannot send feed `id` any more.
    pub(crate) fn ended(&self, peer: SocketAddr, id: u64, message: &str) {
        match self.by_id(id) {
            Some(feed) if feed.peer == peer => feed.end(message),
            _ => tracing::warn!(%peer, id, "feed_ended for a feed this client does not send"),
        }
    }

    pub(crate) fn input_done(&self, peer: SocketAddr, id: u64, input: u64, error: Option<String>) {
        let waiting = self
            .by_id(id)
            .filter(|f| f.peer == peer)
            .and_then(|f| f.inputs.lock().unwrap().remove(&input));
        if let Some(tx) = waiting {
            let _ = tx.send(error);
        }
    }
}

/// One watcher's hold on a feed; the last one dropped stops it.
struct Watch {
    state: Arc<AppState>,
    feed: Arc<Feed>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        let mut live = self.state.feeds.live.lock().unwrap();
        if self.feed.watchers.fetch_sub(1, Ordering::SeqCst) > 1 {
            return;
        }
        let key = (self.feed.pane.clone(), self.feed.side);
        if live.get(&key).is_some_and(|f| f.id == self.feed.id) {
            live.remove(&key);
        }
        self.feed.end("nobody is watching");
        let (out, id) = (self.feed.out.clone(), self.feed.id);
        // A full queue must not lose the stop: the client would go on taking pictures.
        tokio::spawn(async move {
            let _ = out.send(ServerMsg::FeedStop { id }).await;
        });
    }
}

/// Join the pane's feed, or start one with the newest client that can send it.
async fn join(state: &Arc<AppState>, pane: &str, side: Side) -> Result<(Watch, watch::Receiver<Latest>), String> {
    let candidates: Vec<_> = state
        .feeds
        .offered
        .lock()
        .unwrap()
        .iter()
        .rev()
        .filter(|o| o.side == side)
        .map(|o| (o.peer, o.out.clone(), o.device.clone()))
        .collect();
    let mut refusals = Vec::new();
    let mut candidates = candidates.into_iter();
    loop {
        let (watching, started) = {
            let mut live = state.feeds.live.lock().unwrap();
            let key = (pane.to_string(), side);
            let current = live
                .get(&key)
                .filter(|f| !matches!(*f.latest.borrow(), Latest::Ended(_)))
                .cloned();
            let (feed, started) = match current {
                Some(feed) => (feed, false),
                None => {
                    let Some((peer, out, device)) = candidates.next() else { break };
                    let feed = Arc::new(Feed {
                        id: state.feeds.next.fetch_add(1, Ordering::SeqCst) + 1,
                        pane: pane.to_string(),
                        side,
                        peer,
                        device,
                        out,
                        latest: watch::Sender::new(Latest::Waiting),
                        watchers: AtomicU64::new(0),
                        inputs: Default::default(),
                    });
                    live.insert(key, feed.clone());
                    (feed, true)
                }
            };
            feed.watchers.fetch_add(1, Ordering::SeqCst);
            (Watch { state: state.clone(), feed }, started)
        };
        if started {
            let id = watching.feed.id;
            tracing::info!(pane, id, peer = %watching.feed.peer, "feed started");
            if watching.feed.out.send(ServerMsg::FeedStart { id, pane: pane.to_string() }).await.is_err() {
                watching.feed.end("the client's connection is closed");
            }
        }
        let mut latest = watching.feed.latest.subscribe();
        let first = tokio::time::timeout(FIRST_PICTURE, latest.wait_for(|l| !matches!(l, Latest::Waiting)))
            .await
            .map(|r| r.map(|l| l.clone()));
        match first {
            Ok(Ok(Latest::Picture(_))) => return Ok((watching, latest)),
            Ok(Ok(Latest::Ended(why))) => refusals.push(why),
            _ => {
                let why = format!("no picture within {}s", FIRST_PICTURE.as_secs());
                watching.feed.end(&why);
                refusals.push(why);
            }
        }
    }
    Err(if refusals.is_empty() {
        let app = match side {
            Side::Mac => "the Mac app running",
            Side::Phone => "Wheel open on the iPhone",
        };
        format!("no client is connected that can send pane {pane} (is {app}?)")
    } else {
        format!("cannot watch pane {pane}: {}", refusals.join("; "))
    })
}

pub(crate) fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/feed/{pane}/feed", get(watch_pane))
        .route("/feed/{pane}/input", post(input))
        .route("/feed/{pane}/phone/feed", get(watch_phone))
        .route("/feed/{pane}/phone/input", post(phone_input))
        .route(
            "/feed-picture/{id}",
            put(put_picture).layer(DefaultBodyLimit::max(MAX_PICTURE)),
        )
        .with_state(state)
}

fn admit(state: &AppState, headers: &HeaderMap, listener: Listener) -> Result<Caller, Box<Response>> {
    state
        .admit("feed", headers, crate::uploads::bearer(headers), listener)
        .map_err(|status| Box::new(status.into_response()))
}

async fn watch_pane(
    State(state): State<Arc<AppState>>,
    Extension(listener): Extension<Listener>,
    UrlPath(pane): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    watch_side(state, listener, pane, headers, Side::Mac).await
}

async fn watch_phone(
    State(state): State<Arc<AppState>>,
    Extension(listener): Extension<Listener>,
    UrlPath(pane): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    watch_side(state, listener, pane, headers, Side::Phone).await
}

async fn phone_input(
    State(state): State<Arc<AppState>>,
    Extension(listener): Extension<Listener>,
    headers: HeaderMap,
) -> Response {
    if let Err(refused) = admit(&state, &headers, listener) {
        return *refused;
    }
    (StatusCode::FORBIDDEN, "the iPhone takes no input from a feed").into_response()
}

async fn watch_side(state: Arc<AppState>, listener: Listener, pane: String, headers: HeaderMap, side: Side) -> Response {
    let device = match admit(&state, &headers, listener) {
        Ok(Caller::Local | Caller::Child(_)) => None,
        Ok(Caller::Device(id)) => Some(id),
        Err(refused) => return *refused,
    };
    if pane == APP && side == Side::Phone {
        return (StatusCode::NOT_FOUND, "the whole window is the Mac's only").into_response();
    }
    if pane != APP && !state.pane_exists(&pane) {
        return (StatusCode::NOT_FOUND, format!("no such pane {pane}")).into_response();
    }
    let (watching, mut latest) = match join(&state, &pane, side).await {
        Ok(joined) => joined,
        Err(why) => return (StatusCode::CONFLICT, why).into_response(),
    };
    latest.mark_changed();
    let parts = futures_util::stream::unfold(Some((watching, latest, device)), |held| async move {
        let (watching, mut latest, device) = held?;
        loop {
            let changed = tokio::time::timeout(PANE_CHECK, latest.changed()).await;
            if watching.feed.pane != APP && !watching.state.pane_exists(&watching.feed.pane) {
                watching.feed.end("the pane closed");
            }
            // A device no longer paired is sent nothing more; the feed goes on for the others.
            if device.as_deref().is_some_and(|id| watching.state.devices.name(id).is_none()) {
                return None;
            }
            let now = latest.borrow_and_update().clone();
            match now {
                Latest::Ended(_) => {
                    let end = Bytes::from(format!("--{BOUNDARY}--\r\n"));
                    return Some((Ok::<_, Infallible>(end), None));
                }
                Latest::Picture(part) if matches!(changed, Ok(Ok(()))) => {
                    return Some((Ok(part), Some((watching, latest, device))));
                }
                _ => {}
            }
        }
    });
    let kind = format!("multipart/x-mixed-replace; boundary={BOUNDARY}");
    ([(header::CONTENT_TYPE, kind)], Body::from_stream(parts)).into_response()
}

/// One part of the stream. A label that could end its header line is refused.
fn part(query: &HashMap<String, String>, jpeg: &[u8]) -> Result<Bytes, String> {
    let mut head = format!("--{BOUNDARY}\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n", jpeg.len());
    for (key, name) in [("time", "X-Time-Ms"), ("pointer", "X-Pointer"), ("buttons", "X-Buttons"), ("keys", "X-Keys")] {
        let Some(value) = query.get(key).filter(|v| !v.is_empty()) else { continue };
        let valid = value.len() <= 256
            && value.bytes().all(|b| (b' '..=b'~').contains(&b))
            && match key {
                "time" => value.parse::<u64>().is_ok(),
                "pointer" => value
                    .split_once(',')
                    .is_some_and(|(x, y)| x.parse::<f64>().is_ok() && y.parse::<f64>().is_ok()),
                _ => true,
            };
        if !valid {
            return Err(format!("bad {key}"));
        }
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    Ok(Bytes::from([head.as_bytes(), jpeg, b"\r\n"].concat()))
}

/// `PUT /feed-picture/<id>`: the sending client's next picture. 410 tells it the feed is over.
async fn put_picture(
    State(state): State<Arc<AppState>>,
    Admitted(caller): Admitted,
    UrlPath(id): UrlPath<u64>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let device = match &caller {
        Caller::Local | Caller::Child(_) => None,
        Caller::Device(id) => Some(id.as_str()),
    };
    let Some(feed) = state.feeds.by_id(id).filter(|f| f.device.as_deref() == device) else {
        return StatusCode::GONE.into_response();
    };
    if matches!(*feed.latest.borrow(), Latest::Ended(_)) {
        return StatusCode::GONE.into_response();
    }
    if !body.starts_with(b"\xff\xd8") {
        return (StatusCode::BAD_REQUEST, "not a JPEG").into_response();
    }
    match part(&query, &body) {
        Ok(part) => {
            feed.latest.send_if_modified(|latest| {
                if matches!(latest, Latest::Ended(_)) {
                    return false;
                }
                *latest = Latest::Picture(part);
                true
            });
            StatusCode::NO_CONTENT.into_response()
        }
        Err(why) => (StatusCode::BAD_REQUEST, why).into_response(),
    }
}

/// What `events` type into a terminal. A terminal hears no key being released and no modifier by
/// itself, so a chord is named whole (`ctrl+c`).
fn terminal_bytes(events: &[FeedEvent]) -> Result<Vec<u8>, &'static str> {
    let mut bytes = Vec::new();
    for event in events {
        if event.kind != "key" {
            return Err("a terminal takes keys only");
        }
        if event.press.as_deref() == Some("up") {
            continue;
        }
        let key = event.key.as_deref().and_then(wheel_proto::key_bytes);
        bytes.extend(key.ok_or("not a key a terminal takes (name a chord whole, as ctrl+c)")?);
    }
    Ok(bytes)
}

/// `POST /feed/<pane>/input`: clicks and keys for a pane being watched. Nothing is typed into an
/// agent's chat this way (ADR-0054), and what was typed is never logged.
async fn input(
    State(state): State<Arc<AppState>>,
    Admitted(caller): Admitted,
    UrlPath(pane): UrlPath<String>,
    Json(events): Json<Vec<FeedEvent>>,
) -> Response {
    if pane == APP {
        return (StatusCode::FORBIDDEN, "the whole window is watched only; send input to one pane's feed").into_response();
    }
    // A mirror takes what the pane it shows would.
    let (source, agent) = {
        let spaces = state.spaces.lock().unwrap();
        match wheel_proto::shown_pane(&spaces.spaces, &pane) {
            Some((source, kind)) => (source.to_string(), matches!(kind, PaneKind::Agent { .. })),
            None => return (StatusCode::NOT_FOUND, format!("no such pane {pane}")).into_response(),
        }
    };
    if agent {
        return (StatusCode::FORBIDDEN, "an agent's chat takes no input from a feed").into_response();
    }
    if events.is_empty() || events.len() > MAX_EVENTS {
        return (StatusCode::BAD_REQUEST, format!("send 1 to {MAX_EVENTS} events")).into_response();
    }
    // A terminal's keys are written by wheeld itself, never through the app's keyboard.
    let terminal = match state.terminal_agent(&pane) {
        Some(Ok(_)) => return (StatusCode::FORBIDDEN, "a coding agent is running in this terminal").into_response(),
        Some(Err(_)) => Some(state.pane_term(&source)),
        None => None,
    };
    let Some(feed) = state.feeds.live.lock().unwrap().get(&(pane.clone(), Side::Mac)).cloned() else {
        return (StatusCode::CONFLICT, "nothing is watching this pane").into_response();
    };
    if let Some(term) = terminal {
        let Some(term) = term else {
            return (StatusCode::CONFLICT, "the pane's terminal is gone").into_response();
        };
        if let Some(why) = matches!(caller, Caller::Child(_)).then(|| state.child_typing_refusal(&term.id)).flatten() {
            tracing::warn!(pane, "feed input refused: a child's token, and the agent waits on the person");
            return (StatusCode::FORBIDDEN, why).into_response();
        }
        tracing::info!(pane, id = feed.id, events = events.len(), "feed input to a terminal");
        return match terminal_bytes(&events) {
            Err(why) => (StatusCode::CONFLICT, why).into_response(),
            Ok(bytes) => match state.person_typed(&term, bytes, matches!(caller, Caller::Child(_))) {
                Ok(()) => StatusCode::NO_CONTENT.into_response(),
                Err(error) => (StatusCode::CONFLICT, error.to_string()).into_response(),
            },
        };
    }
    // Not `req`: a `req` on the wire is a client's own request number, which it waits on.
    let number = state.feeds.next.fetch_add(1, Ordering::SeqCst) + 1;
    let (tx, rx) = oneshot::channel();
    feed.inputs.lock().unwrap().insert(number, tx);
    tracing::info!(pane, id = feed.id, events = events.len(), "feed input");
    let sent = feed.out.send(ServerMsg::FeedInput { id: feed.id, input: number, events }).await;
    let answer = match sent {
        Ok(()) => tokio::time::timeout(INPUT_WAIT, rx).await.ok().and_then(Result::ok),
        Err(_) => None,
    };
    feed.inputs.lock().unwrap().remove(&number);
    match answer {
        Some(None) => StatusCode::NO_CONTENT.into_response(),
        Some(Some(error)) => (StatusCode::CONFLICT, error).into_response(),
        None => (StatusCode::GATEWAY_TIMEOUT, "the app did not say it applied the input").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: &str, press: Option<&str>) -> FeedEvent {
        FeedEvent { kind: "key".into(), x: 0., y: 0., button: None, key: Some(key.into()), press: press.map(Into::into) }
    }

    #[test]
    fn a_terminal_is_typed_a_keys_bytes_once() {
        let events = [key("l", Some("down")), key("l", Some("up")), key("Enter", None), key("ArrowUp", None), key("ctrl+c", None)];
        assert_eq!(terminal_bytes(&events).unwrap(), b"l\r\x1b[A\x03");
        assert!(terminal_bytes(&[key("Shift", Some("down"))]).is_err());
        assert!(terminal_bytes(&[FeedEvent { kind: "click".into(), ..key("a", None) }]).is_err());
    }
}
