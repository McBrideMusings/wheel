//! Shared by the daemon's integration tests.

use std::cell::RefCell;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

/// How long a wait for something that must happen may last. It only stops a hang: a wait returns as
/// soon as what it waits for comes, and a loaded Mac takes far longer than an idle one. Below
/// nextest's 120 s kill, so the test says what it waited for.
#[allow(dead_code)]
pub const HANG: Duration = Duration::from_secs(60);

/// One step for each look a polling loop takes, until [`HANG`] is over.
#[allow(dead_code)]
pub fn until_hung() -> impl Iterator<Item = ()> {
    let end = Instant::now() + HANG;
    std::iter::once(()).chain(std::iter::from_fn(move || (Instant::now() < end).then_some(())))
}

/// The runtime a test's daemons run on, apart from the test's own, so that every task of theirs can
/// be ended while the test goes on: what a wheeld process exiting does to them.
struct Runtime {
    handle: Handle,
    stop: tokio::sync::oneshot::Sender<()>,
    thread: std::thread::JoinHandle<()>,
}

thread_local! {
    static RUNTIME: RefCell<Option<Runtime>> = const { RefCell::new(None) };
    /// The states of this test's daemons in this process, whose terminals [`remove`] ends.
    static STATES: RefCell<Vec<Arc<wheeld::AppState>>> = const { RefCell::new(Vec::new()) };
    /// This test's wheeld processes, which [`remove`] ends.
    static PROCESSES: RefCell<Vec<Weak<Mutex<Child>>>> = const { RefCell::new(Vec::new()) };
}

fn runtime() -> Handle {
    RUNTIME.with_borrow_mut(|held| {
        held.get_or_insert_with(|| {
            let (made, handle) = std::sync::mpsc::channel();
            let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
            let thread = std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
                made.send(runtime.handle().clone()).unwrap();
                // Ends when `stop` is sent or dropped; dropping the runtime then ends its tasks.
                let _ = runtime.block_on(stopped);
            });
            Runtime { handle: handle.recv().unwrap(), stop, thread }
        })
        .handle
        .clone()
    })
}

/// Run `work` of an `AppState` where its daemon serves, so the tasks it starts end with the daemon's.
#[allow(dead_code)]
pub async fn on_daemon<T: Send + 'static>(work: impl Future<Output = T> + Send + 'static) -> T {
    runtime().spawn(work).await.unwrap()
}

/// [`wheeld::AppState::restore_spaces`] as the daemon at `state` runs it, so the tasks it starts end
/// with the daemon's.
#[allow(dead_code)]
pub async fn restore(state: &Arc<wheeld::AppState>, path: PathBuf) {
    STATES.with_borrow_mut(|states| states.push(state.clone()));
    let state = state.clone();
    on_daemon(async move { state.restore_spaces(path).await.unwrap() }).await;
}

/// A wheeld process of a test's own. It and every program it started are killed when this is
/// dropped, and by [`remove`] before it deletes, whichever comes first.
#[allow(dead_code)]
pub struct Wheeld(Arc<Mutex<Child>>);

impl Wheeld {
    #[allow(dead_code)]
    pub fn spawn(command: &mut Command) -> Wheeld {
        let child = Arc::new(Mutex::new(command.spawn().unwrap()));
        PROCESSES.with_borrow_mut(|all| all.push(Arc::downgrade(&child)));
        Wheeld(child)
    }

    /// How wheeld exited, or None while it runs.
    #[allow(dead_code)]
    pub fn exited(&self) -> Option<ExitStatus> {
        self.0.lock().unwrap().try_wait().unwrap()
    }

    /// SIGKILL wheeld and nothing it started, for a test of what outlives it.
    #[allow(dead_code)]
    pub fn kill_alone(&self) {
        let mut child = self.0.lock().unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

impl Drop for Wheeld {
    fn drop(&mut self) {
        end(&self.0);
    }
}

fn end(child: &Mutex<Child>) {
    let mut child = child.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Ok(None) = child.try_wait() {
        wheeld::end_trees(&[child.id()]);
        let _ = child.wait();
    }
}

/// Remove a test's folder once nothing of this test's daemons runs to write in it: a wheeld writes a
/// page file back as soon as it is deleted, and a program in one of its terminals writes its own
/// files. Every delete of a folder a daemon wrote in comes here.
#[allow(dead_code)]
pub fn remove(dir: &Path) {
    if let Some(Runtime { stop, thread, .. }) = RUNTIME.take() {
        drop(stop);
        thread.join().unwrap();
    }
    // After the runtime, so no daemon starts a terminal once these are ended.
    for state in STATES.take() {
        state.end_terminals();
    }
    for child in PROCESSES.take().iter().filter_map(Weak::upgrade) {
        end(&child);
    }
    std::fs::remove_dir_all(dir).unwrap_or_else(|e| panic!("cannot remove {}: {e}", dir.display()));
}

/// A new daemon instance directory on every call. A name built from the process id comes round
/// again, and the folder an earlier run left there still holds its machine `wheel.toml`, hooks and all.
#[allow(dead_code)]
pub fn instance_dir(prefix: &str) -> PathBuf {
    tempfile::Builder::new().prefix(prefix).tempdir().unwrap().keep()
}

/// A folder removed when the test ends. A test that fails keeps it, to be looked into.
#[allow(dead_code)]
pub struct Scratch(pub PathBuf);

impl Scratch {
    /// An empty folder of this test process's own.
    #[allow(dead_code)]
    pub fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("wheel-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            remove(&self.0);
        }
    }
}

/// A daemon serving in this process. `abort` stops it as wheeld stops on SIGTERM: it writes the
/// layout a last time, then stops serving and ends its agents, so the agent processes do not run
/// on until the test process exits.
pub struct Daemon {
    #[allow(dead_code)]
    serving: JoinHandle<anyhow::Result<()>>,
    state: Arc<wheeld::AppState>,
}

impl Daemon {
    /// Serve `state` on `listener`, on the runtime [`remove`] ends.
    pub fn serve(listener: TcpListener, state: Arc<wheeld::AppState>) -> Self {
        let listener = listener.into_std().unwrap();
        let runtime = runtime();
        let _on = runtime.enter();
        let listener = TcpListener::from_std(listener).unwrap();
        let serving = tokio::spawn(wheeld::serve(listener, state.clone()));
        STATES.with_borrow_mut(|states| states.push(state.clone()));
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

    #[allow(dead_code)]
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

/// The next frame of a terminal's stream. A stream that goes silent is ended by nextest's limit
/// on a whole test (`.config/nextest.toml`).
#[allow(dead_code)]
pub async fn term_next(ws: &mut TermWs) -> TermFrame {
    use futures_util::StreamExt as _;
    use tokio_tungstenite::tungstenite::Message;
    loop {
        match ws.next().await {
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
