//! Shared by the daemon's integration tests.

use std::sync::Arc;
use tokio::task::JoinHandle;

/// A daemon serving in this process. `abort` stops it as wheeld stops on SIGTERM: it writes the
/// layout a last time, then stops serving and ends its agents, so the agent processes do not run
/// on until the test process exits.
pub struct Daemon {
    serving: JoinHandle<anyhow::Result<()>>,
    state: Arc<wheeld::AppState>,
}

impl Daemon {
    pub fn new(serving: JoinHandle<anyhow::Result<()>>, state: Arc<wheeld::AppState>) -> Self {
        Self { serving, state }
    }

    /// Run the sweep that deletes artifacts whose lifetime is over, as the daemon's timer does.
    #[allow(dead_code)]
    pub fn sweep_artifacts(&self) {
        self.state.artifact_sweep();
    }

    /// The same sweep with the clock `secs` seconds ahead, so a test never waits out a lifetime.
    #[allow(dead_code)]
    pub fn sweep_artifacts_after(&self, secs: u64) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        self.state.artifact_sweep_at(now + secs);
    }

    /// The daemon's state, for a test that changes a setting while it runs.
    #[allow(dead_code)]
    pub fn state(&self) -> &Arc<wheeld::AppState> {
        &self.state
    }

    pub fn abort(&self) {
        self.state.save_layout_now();
        self.serving.abort();
        self.state.stop_agents();
    }
}

/// A raw HTTP request to the daemon with a body: the status code and the response body.
#[allow(dead_code)]
pub async fn http(
    addr: std::net::SocketAddr,
    method: &str,
    target: &str,
    headers: &str,
    body: &[u8],
) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let head = format!(
        "{method} {target} HTTP/1.1\r\nHost: {addr}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    // A refusal can come before the body is read and close the connection; that is the answer.
    let _ = stream.write_all(body).await;
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response).await;
    let text = String::from_utf8_lossy(&response).into_owned();
    let status = text.get(9..12).and_then(|s| s.parse().ok()).unwrap_or(0);
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    (status, body)
}

/// `PUT target` with `body` and `token` to the wheeld whose socket is at `url` (`ws://host:port/ws…`),
/// as a client answers a render (`PUT /render/<id>`): the status and the body.
#[allow(dead_code)]
pub async fn put(url: &str, token: &str, target: &str, body: &[u8]) -> (u16, String) {
    let addr = url.trim_start_matches("ws://").split('/').next().unwrap().parse().unwrap();
    http(addr, "PUT", target, &format!("Authorization: Bearer {token}\r\n"), body).await
}

/// One terminal's own stream (`GET /term/<id>`).
#[allow(dead_code)]
pub type TermWs = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// What one frame of a terminal's stream said.
#[allow(dead_code)]
#[derive(Debug)]
pub enum TermFrame {
    Said(wheel_proto::TermStreamMsg),
    Bytes(Vec<u8>),
    /// wheeld closed the stream.
    Closed,
}

/// Open terminal `id`'s stream at `target` ([`wheel_proto::term_stream_target`]) on the wheeld
/// whose control socket is `url` (`ws://host:port/ws`, with or without its query).
#[allow(dead_code)]
pub async fn term_stream(url: &str, token: &str, target: &str) -> TermWs {
    let base = url.split('?').next().unwrap();
    let url = wheel_proto::sibling_socket(&format!("{base}?token={token}"), target).unwrap();
    tokio_tungstenite::connect_async(url).await.unwrap().0
}

/// Terminal `id`'s stream from a fresh replay, its soft-wrapped lines whole.
#[allow(dead_code)]
pub async fn term_attach(url: &str, token: &str, id: &str) -> TermWs {
    term_stream(url, token, &wheel_proto::term_stream_target(id, None, false)).await
}

/// The next frame of a terminal's stream, failing the test after ten seconds of silence.
#[allow(dead_code)]
pub async fn term_next(ws: &mut TermWs) -> TermFrame {
    use futures_util::StreamExt as _;
    use tokio_tungstenite::tungstenite::Message;
    loop {
        let frame = tokio::time::timeout(std::time::Duration::from_secs(10), ws.next())
            .await
            .expect("the terminal's stream went silent");
        match frame {
            None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return TermFrame::Closed,
            Some(Ok(Message::Binary(bytes))) => return TermFrame::Bytes(bytes.to_vec()),
            Some(Ok(Message::Text(text))) => return TermFrame::Said(serde_json::from_str(&text).unwrap()),
            Some(Ok(_)) => {}
        }
    }
}

/// The `attached` a stream opens with, and the replay of `replay_bytes` that follows it.
#[allow(dead_code)]
pub async fn term_replay(ws: &mut TermWs) -> (wheel_proto::TermStreamMsg, Vec<u8>) {
    let TermFrame::Said(attached @ wheel_proto::TermStreamMsg::Attached { .. }) = term_next(ws).await else {
        panic!("a stream opens with attached")
    };
    let wheel_proto::TermStreamMsg::Attached { replay_bytes, .. } = attached else { unreachable!() };
    let mut replay = Vec::new();
    while replay.len() < replay_bytes {
        match term_next(ws).await {
            TermFrame::Bytes(bytes) => replay.extend(bytes),
            other => panic!("the replay was cut short by {other:?}"),
        }
    }
    assert_eq!(replay.len(), replay_bytes);
    (attached, replay)
}

/// Every byte the stream sends until `needle` appears in it.
#[allow(dead_code)]
pub async fn term_read_until(ws: &mut TermWs, needle: &str) -> String {
    let mut seen = Vec::new();
    while !String::from_utf8_lossy(&seen).contains(needle) {
        match term_next(ws).await {
            TermFrame::Bytes(bytes) => seen.extend(bytes),
            TermFrame::Said(_) => {}
            TermFrame::Closed => panic!("the stream closed before {needle:?}: {:?}", String::from_utf8_lossy(&seen)),
        }
    }
    String::from_utf8_lossy(&seen).into_owned()
}

/// Type `bytes` into terminal `id` on an input-only stream, returning once wheeld has read them.
#[allow(dead_code)]
pub async fn term_type(url: &str, token: &str, id: &str, bytes: &[u8]) {
    use futures_util::{SinkExt as _, StreamExt as _};
    use tokio_tungstenite::tungstenite::Message;
    let mut ws = term_stream(url, token, &wheel_proto::term_input_target(id)).await;
    ws.send(Message::binary(bytes.to_vec())).await.unwrap();
    ws.close(None).await.unwrap();
    while let Some(Ok(_)) = ws.next().await {}
}
