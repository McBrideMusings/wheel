//! `GET /term/<id>`: one terminal on a WebSocket of its own ([`wheel_proto::term_stream_target`]).
//! Output goes out as binary frames, replay first; every binary frame that comes in is input. A
//! stream that falls behind continues from where it was while the terminal still holds that
//! output, and starts over from a fresh replay when it does not. One busy terminal therefore
//! holds up only its own stream, never the control socket or another terminal.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Router};
use futures_util::{SinkExt as _, StreamExt as _};
use tokio::sync::broadcast;
use wheel_proto::{TermPosition, TermStreamMsg};

use crate::pty::{Attachment, Position, Term, TermEvent};
use crate::server::{AppState, Caller, Listener};

/// The most one binary frame carries: a replay, or output that queued while the socket was busy.
const FRAME_MAX: usize = 64 * 1024;

pub(crate) fn router(state: Arc<AppState>) -> Router {
    Router::new().route("/term/{id}", get(open)).with_state(state)
}

async fn open(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    Extension(listener): Extension<Listener>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let via = format!("term {peer}");
    let caller = match state.admit(&via, &headers, query.get("token").map(String::as_str), listener) {
        Ok(caller) => caller,
        Err(status) => return status.into_response(),
    };
    let caller_kind = caller.clone();
    let device = match caller {
        Caller::Device(id) => Some(id),
        Caller::Local | Caller::Child(_) => None,
    };
    let child = matches!(caller_kind, Caller::Child(_));
    let Some(term) = state.term(&id) else {
        return (StatusCode::NOT_FOUND, format!("no terminal {id}")).into_response();
    };
    let from = query.get("from").and_then(|f| TermPosition::parse(f)).and_then(|p| position(&p));
    let whole_lines = query.get("whole_lines").is_some_and(|v| v == "1");
    let silent = query.get("output").is_some_and(|v| v == "none");
    ws.on_upgrade(move |socket| async move {
        // Subscribed before the device is checked: a revoke from here on ends the stream.
        let mut revoked = state.revoked.subscribe();
        let mut stopping = state.stopping.subscribe();
        if device.as_deref().is_some_and(|id| state.devices.name(id).is_none()) {
            return;
        }
        let gone = async {
            loop {
                tokio::select! {
                    _ = stopping.recv() => return,
                    // Any revocation: the device is gone from the store when it was this one's.
                    _ = revoked.recv(), if device.is_some() => {
                        if device.as_deref().is_some_and(|id| state.devices.name(id).is_none()) {
                            tracing::warn!(%peer, term = %term.id, "device revoked; closing its terminal stream");
                            return;
                        }
                    }
                }
            }
        };
        tokio::select! {
            _ = gone => {}
            _ = stream(socket, state.clone(), term.clone(), from, whole_lines, silent, child, peer) => {}
        }
    })
}

/// The wire form of a position: its epoch in hex.
pub(crate) fn wire(at: Position) -> TermPosition {
    TermPosition { epoch: format!("{:x}", at.epoch), offset: at.offset }
}

fn position(at: &TermPosition) -> Option<Position> {
    Some(Position { epoch: u64::from_str_radix(&at.epoch, 16).ok()?, offset: at.offset })
}

/// `silent`: input only ([`wheel_proto::term_input_target`]), so nothing goes out.
#[allow(clippy::too_many_arguments)]
async fn stream(socket: WebSocket, state: Arc<AppState>, term: Arc<Term>, from: Option<Position>, whole_lines: bool, silent: bool, child: bool, peer: SocketAddr) {
    let (mut sink, mut incoming) = socket.split();
    let (refused_tx, refused) = tokio::sync::oneshot::channel::<&'static str>();
    let input = {
        let (state, term) = (state.clone(), term.clone());
        async move {
            let mut refused_tx = Some(refused_tx);
            while let Some(Ok(message)) = incoming.next().await {
                match message {
                    Message::Binary(bytes) => {
                        if let Some(why) = child.then(|| state.child_typing_refusal(&term.id)).flatten() {
                            tracing::warn!(term = %term.id, "input refused: a child's token, and the agent waits on the person");
                            if let Some(tx) = refused_tx.take() {
                                let _ = tx.send(why);
                            }
                            std::future::pending::<()>().await;
                        }
                        if !child && crate::tokens::answers_a_prompt(&bytes) {
                            state.waiting.remove(&term.id);
                        }
                        state.term_input_answers_prompt(&term.id, &bytes);
                        // Input is logged by size only: it carries whatever the person types, passwords included.
                        tracing::debug!(term = %term.id, bytes = bytes.len(), "input");
                        if term.write(bytes.to_vec()).is_err() {
                            return;
                        }
                    }
                    Message::Close(_) => return,
                    _ => {}
                }
            }
        }
    };
    // A refusal closes the socket with why, which `wheel term send` prints.
    let why = tokio::select! {
        _ = input => None,
        Ok(why) = refused => Some(why),
        _ = output(&mut sink, &state, &term, from, whole_lines, peer), if !silent => None,
    };
    if let Some(why) = why {
        let frame = axum::extract::ws::CloseFrame { code: axum::extract::ws::close_code::POLICY, reason: why.into() };
        let _ = sink.send(Message::Close(Some(frame))).await;
        return;
    }
    if silent {
        return;
    }
    tracing::info!(%peer, term = %term.id, "term stream closed");
}

/// The replay, then live output, until the shell ends or the client goes.
async fn output<S>(mut sink: S, state: &AppState, term: &Term, mut from: Option<Position>, whole_lines: bool, peer: SocketAddr)
where
    S: futures_util::Sink<Message> + Unpin,
{
    loop {
        let Some(Attachment { replay, resumed, at, exited, mut rx }) = term.resume(whole_lines, from).await else {
            tracing::warn!(%peer, term = %term.id, "attach failed; the terminal's screen is gone");
            return;
        };
        tracing::info!(%peer, term = %term.id, replay_bytes = replay.len(), resumed, asked = from.is_some(), "term stream attached");
        let size = term.info();
        let attached = TermStreamMsg::Attached { replay_bytes: replay.len(), resumed, at: wire(at), cols: size.cols, rows: size.rows };
        if send_text(&mut sink, &attached).await.is_err() {
            return;
        }
        for chunk in replay.chunks(FRAME_MAX) {
            if sink.send(Message::Binary(chunk.to_vec().into())).await.is_err() {
                return;
            }
        }
        if let Some(code) = exited {
            return ended(&mut sink, state, term, code).await;
        }
        let mut sent = at;
        loop {
            let event = rx.recv().await;
            let mut frame = match event {
                Ok(TermEvent::Output(bytes)) => bytes.to_vec(),
                Ok(TermEvent::Exited(code)) => return ended(&mut sink, state, term, code).await,
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    // Continue from what this stream sent: the terminal holds recent output, so
                    // a stream that fell a little behind gets only what it missed.
                    tracing::warn!(%peer, term = %term.id, skipped, "term stream fell behind; resuming");
                    from = Some(sent);
                    break;
                }
                Err(broadcast::error::RecvError::Closed) => return,
            };
            // Output that queued while the socket was busy goes out together.
            let mut exit = None;
            let mut lagged = false;
            while frame.len() < FRAME_MAX {
                match rx.try_recv() {
                    Ok(TermEvent::Output(bytes)) => frame.extend_from_slice(&bytes),
                    Ok(TermEvent::Exited(code)) => {
                        exit = Some(code);
                        break;
                    }
                    // Falling behind mid-drain resumes from what was sent, like the recv above.
                    Err(broadcast::error::TryRecvError::Lagged(_)) => {
                        lagged = true;
                        break;
                    }
                    Err(_) => break,
                }
            }
            sent.offset += frame.len() as u64;
            if sink.send(Message::Binary(frame.into())).await.is_err() {
                return;
            }
            if lagged {
                tracing::warn!(%peer, term = %term.id, "term stream fell behind; resuming");
                from = Some(sent);
                break;
            }
            if let Some(code) = exit {
                return ended(&mut sink, state, term, code).await;
            }
        }
    }
}

/// Tell the client the shell ended; once it has heard, the terminal can go.
async fn ended<S>(sink: &mut S, state: &AppState, term: &Term, code: Option<u32>)
where
    S: futures_util::Sink<Message> + Unpin,
{
    if send_text(sink, &TermStreamMsg::Exited { code }).await.is_ok() {
        state.exit_delivered(&term.id);
    }
    let _ = sink.close().await;
}

async fn send_text<S>(sink: &mut S, message: &TermStreamMsg) -> Result<(), ()>
where
    S: futures_util::Sink<Message> + Unpin,
{
    let text = serde_json::to_string(message).expect("a TermStreamMsg serializes");
    sink.send(Message::Text(text.into())).await.map_err(drop)
}
