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
