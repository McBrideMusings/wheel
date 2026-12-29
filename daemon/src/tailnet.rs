//! The tailnet route (ADR-0062): wheeld's own Tailscale node, serving the daemon's routes over
//! https with the certificate Tailscale issues, to callers WhoIs names as the node's owner or as a
//! login in `server.tailnet.allow`. Off unless `server.tailnet.enabled` is true.
//!
//! One supervisor follows the setting while wheeld runs. State changes come from the node's own
//! notification stream; status, caller identity and the certificate from its local API.

use std::collections::HashMap;
use std::future::Future as _;
use std::io::BufRead as _;
use std::net::{IpAddr, SocketAddr};
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use base64::Engine as _;
use rustls_pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader, ReadBuf};
use tokio::net::UnixStream;
use tokio::sync::{broadcast, mpsc};
use tokio_rustls::{server::TlsStream, TlsAcceptor};
use tokio_util::sync::{CancellationToken, WaitForCancellationFutureOwned};
use wheel_proto::{ServerMsg, TailnetInfo, TailnetState};
use wheel_tailnet::{LocalApi, Node};

use crate::remote::{Seated, Slot, Slots, HANDSHAKE_WAIT};
use crate::AppState;

const PORT: u16 = 443;
/// How long a certificate is served before the node is asked for it again; it renews its own.
const CERT_KEPT: Duration = Duration::from_secs(600);
/// A first certificate is ordered from Let's Encrypt, which takes tens of seconds.
const CERT_WAIT: Duration = Duration::from_secs(120);
const API_WAIT: Duration = Duration::from_secs(10);

/// Where the node stands, and the connections it holds open.
#[derive(Default)]
pub(crate) struct Tailnet {
    info: Mutex<TailnetInfo>,
    open: Mutex<HashMap<u64, (Caller, Own, CancellationToken)>>,
    cert: Mutex<Cert>,
}

/// Whether the running node can present a certificate, so `https` at its address answers.
#[derive(Clone, Default)]
enum Cert {
    /// None fetched yet: a first one comes from Let's Encrypt and takes tens of seconds.
    #[default]
    Waiting,
    Ready,
    Failed(String),
}

impl Tailnet {
    pub(crate) fn info(&self) -> TailnetInfo {
        let info = self.info.lock().unwrap().clone();
        match (info.state, self.cert.lock().unwrap().clone()) {
            (TailnetState::Running, Cert::Waiting) => TailnetInfo { state: TailnetState::Starting, ..info },
            (TailnetState::Running, Cert::Failed(problem)) => TailnetInfo { state: TailnetState::Failed, problem: Some(problem), ..info },
            _ => info,
        }
    }

    /// The tailnet node on the far end of the open connection `id`.
    pub(crate) fn node_of(&self, id: u64) -> Option<String> {
        self.open.lock().unwrap().get(&id).map(|(caller, ..)| caller.node.clone())
    }

    fn set(&self, next: TailnetInfo) {
        let mut info = self.info.lock().unwrap();
        if *info == next {
            return;
        }
        match next.state {
            TailnetState::Failed => tracing::error!(problem = ?next.problem, "tailnet failed"),
            TailnetState::NeedsLogin => {
                tracing::info!("tailnet node needs a login; `wheel status` on this machine shows the link")
            }
            state => tracing::info!(?state, url = ?next.url, "tailnet"),
        }
        *info = next;
    }

    fn failed(&self, problem: String) {
        self.set(TailnetInfo { state: TailnetState::Failed, problem: Some(problem), ..Default::default() });
    }

    /// Close every open connection whose caller `allow` no longer lets in.
    fn recheck(&self, allow: &[String]) {
        for (caller, own, cut) in self.open.lock().unwrap().values() {
            if let Err(why) = admit(own, caller, allow) {
                tracing::warn!(login = %caller.login, node = %caller.name, why, "tailnet connection closed");
                cut.cancel();
            }
        }
    }
}

/// Apply `change` to the node's record and tell this machine's clients when what they see moved.
fn report(state: &AppState, change: impl FnOnce(&Tailnet)) {
    let before = state.tailnet.info();
    change(&state.tailnet);
    let after = state.tailnet.info();
    if before != after {
        let _ = state.global.send(ServerMsg::TailnetChanged { tailnet: after });
    }
}

/// This node, as admission compares a caller against it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Own {
    user: i64,
    tagged: bool,
}

/// A connection's far end, as WhoIs names it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Caller {
    /// Tailscale's stable node id: what the node's device is keyed by.
    pub node: String,
    pub name: String,
    pub login: String,
    user: i64,
    tagged: bool,
}

/// Whether `caller` may use this daemon: the owner (neither node tagged, one user), or an untagged
/// login that `allow` lists.
fn admit(own: &Own, caller: &Caller, allow: &[String]) -> Result<(), &'static str> {
    if caller.tagged {
        return Err("the caller is a tagged node, which belongs to no person");
    }
    if !own.tagged && own.user != 0 && caller.user == own.user {
        return Ok(());
    }
    if allow.iter().any(|login| login.trim().eq_ignore_ascii_case(&caller.login)) && !caller.login.is_empty() {
        return Ok(());
    }
    Err("not the node's owner, and server.tailnet.allow does not list this login")
}

/// The node's tailnet name: `wheel-<host>`, or `<instance>-<host>` for another instance.
fn node_name(instance: &str, host: &str) -> String {
    let short = host.split('.').next().unwrap_or_default();
    let name: String = format!("{instance}-{short}")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .take(63)
        .collect();
    name.trim_matches('-').to_string()
}

#[derive(Deserialize, Default)]
struct Status {
    #[serde(rename = "BackendState", default)]
    backend: String,
    #[serde(rename = "AuthURL", default)]
    auth_url: String,
    #[serde(rename = "Self", default)]
    own: Option<StatusSelf>,
    #[serde(rename = "CertDomains", default)]
    cert_domains: Option<Vec<String>>,
}

#[derive(Deserialize, Default)]
struct StatusSelf {
    #[serde(rename = "UserID", default)]
    user: i64,
    #[serde(rename = "Tags", default)]
    tags: Option<Vec<String>>,
}

impl Status {
    fn own(&self) -> Own {
        self.own.as_ref().map_or_else(Own::default, |s| Own {
            user: s.user,
            tagged: s.tags.as_ref().is_some_and(|t| !t.is_empty()),
        })
    }

    fn domain(&self) -> Option<&str> {
        self.cert_domains.as_ref()?.first().map(|d| d.trim_end_matches('.'))
    }

    fn info(&self) -> TailnetInfo {
        let plain = |state| TailnetInfo { state, ..Default::default() };
        match self.backend.as_str() {
            "NeedsLogin" if !self.auth_url.is_empty() => TailnetInfo {
                login_url: Some(self.auth_url.clone()),
                ..plain(TailnetState::NeedsLogin)
            },
            "NeedsMachineAuth" => plain(TailnetState::NeedsApproval),
            "Running" => match self.domain() {
                Some(domain) => TailnetInfo { url: Some(format!("https://{domain}")), ..plain(TailnetState::Running) },
                None => TailnetInfo {
                    problem: Some("this tailnet issues no certificates: turn on HTTPS Certificates in its DNS settings".into()),
                    ..plain(TailnetState::Failed)
                },
            },
            _ => plain(TailnetState::Starting),
        }
    }
}

#[derive(Deserialize)]
struct WhoIs {
    #[serde(rename = "Node")]
    node: WhoIsNode,
    #[serde(rename = "UserProfile")]
    user: WhoIsUser,
}

#[derive(Deserialize)]
struct WhoIsNode {
    #[serde(rename = "StableID")]
    id: String,
    #[serde(rename = "ComputedName", default)]
    name: String,
    #[serde(rename = "User", default)]
    user: i64,
    #[serde(rename = "Tags", default)]
    tags: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct WhoIsUser {
    #[serde(rename = "LoginName", default)]
    login: String,
}

fn caller(json: &[u8]) -> anyhow::Result<Caller> {
    let who: WhoIs = serde_json::from_slice(json)?;
    anyhow::ensure!(!who.node.id.is_empty(), "WhoIs named no node");
    Ok(Caller {
        tagged: who.node.tags.is_some_and(|t| !t.is_empty()),
        node: who.node.id,
        name: who.node.name,
        user: who.node.user,
        login: who.user.login,
    })
}

fn basic(api: &LocalApi) -> String {
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!(":{}", api.credential)))
}

/// One GET of the node's local API.
async fn get(api: &LocalApi, path: String, wait: Duration) -> anyhow::Result<Vec<u8>> {
    let api = api.clone();
    tokio::task::spawn_blocking(move || {
        let mut response = ureq::get(format!("http://{}{path}", api.address))
            .config()
            // An HTTP_PROXY in wheeld's environment is never between it and itself.
            .proxy(None)
            .http_status_as_error(false)
            .timeout_global(Some(wait))
            .build()
            .header("Sec-Tailscale", "localapi")
            .header("Authorization", basic(&api))
            .call()?;
        let status = response.status();
        let body = response.body_mut().read_to_vec()?;
        anyhow::ensure!(status.is_success(), "{status}: {}", String::from_utf8_lossy(&body).trim());
        Ok(body)
    })
    .await?
}

/// The node's notification stream, one JSON line for each change. HTTP/1.0, so the body is the
/// lines themselves and dropping the reader closes it.
async fn watch(api: &LocalApi) -> anyhow::Result<tokio::io::Lines<BufReader<tokio::net::TcpStream>>> {
    let mut stream = tokio::net::TcpStream::connect(&api.address).await?;
    // 2 is NotifyInitialState: the first line comes at once.
    let request = format!(
        "GET /localapi/v0/watch-ipn-bus?mask=2 HTTP/1.0\r\nHost: {}\r\nSec-Tailscale: localapi\r\nAuthorization: {}\r\n\r\n",
        api.address,
        basic(api)
    );
    stream.write_all(request.as_bytes()).await?;
    let mut lines = BufReader::new(stream).lines();
    let first = lines.next_line().await?.unwrap_or_default();
    anyhow::ensure!(first.split(' ').nth(1) == Some("200"), "the node refused its notification stream: {first}");
    while lines.next_line().await?.is_some_and(|l| !l.is_empty()) {}
    Ok(lines)
}

/// The node's certificate for `domain`, as a TLS acceptor kept for [`CERT_KEPT`].
struct Certificate {
    state: Arc<AppState>,
    api: LocalApi,
    domain: String,
    kept: tokio::sync::Mutex<Option<(Instant, TlsAcceptor)>>,
}

impl Certificate {
    async fn acceptor(&self) -> anyhow::Result<TlsAcceptor> {
        let fetched = self.fetch().await;
        let cert = match &fetched {
            Ok(_) => Cert::Ready,
            Err(e) => {
                let problem = format!("{e:#}");
                tracing::error!(problem, "tailnet certificate");
                Cert::Failed(problem)
            }
        };
        report(&self.state, |t| *t.cert.lock().unwrap() = cert);
        fetched
    }

    async fn fetch(&self) -> anyhow::Result<TlsAcceptor> {
        let mut kept = self.kept.lock().await;
        if let Some((at, acceptor)) = kept.as_ref() {
            if at.elapsed() < CERT_KEPT {
                return Ok(acceptor.clone());
            }
        }
        let pem = get(&self.api, format!("/localapi/v0/cert/{}?type=pair", self.domain), CERT_WAIT)
            .await
            .with_context(|| format!("no certificate for {}", self.domain))?;
        let key = PrivateKeyDer::from_pem_slice(&pem).context("the node's certificate has no key")?;
        let chain: Vec<_> = CertificateDer::pem_slice_iter(&pem).collect::<Result<_, _>>()?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(chain, key)?;
        let acceptor = TlsAcceptor::from(Arc::new(config));
        tracing::info!(domain = %self.domain, "tailnet certificate fetched");
        *kept = Some((Instant::now(), acceptor.clone()));
        Ok(acceptor)
    }
}

/// An open connection: it holds its slot, and ends when it is cut.
struct Conn {
    io: TlsStream<UnixStream>,
    read_cut: Pin<Box<WaitForCancellationFutureOwned>>,
    write_cut: Pin<Box<WaitForCancellationFutureOwned>>,
    slot: Slot,
    state: Arc<AppState>,
    id: u64,
}

impl Seated for Conn {
    fn slot(&self) -> Option<Slot> {
        Some(self.slot.clone())
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.state.tailnet.open.lock().unwrap().remove(&self.id);
    }
}

fn cut_off() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::ConnectionAborted, "the tailnet connection was closed")
}

impl AsyncRead for Conn {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        if self.read_cut.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(cut_off()));
        }
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl AsyncWrite for Conn {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        if self.write_cut.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(cut_off()));
        }
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        if self.write_cut.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Err(cut_off()));
        }
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

/// What a request on the tailnet listener carries: its connection's address and caller, and
/// whether that caller was let in.
#[derive(Clone, Debug)]
pub(crate) struct Peer {
    id: u64,
    addr: SocketAddr,
    pub caller: Caller,
    admitted: bool,
}

struct TailnetListener {
    ready: mpsc::Receiver<(Conn, Peer)>,
}

impl axum::serve::Listener for TailnetListener {
    type Io = Conn;
    type Addr = Peer;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.ready.recv().await {
            Some(next) => next,
            // The session is ending; it drops this task.
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(Peer { id: 0, addr: SocketAddr::from(([0, 0, 0, 0], PORT)), caller: Caller::default(), admitted: false })
    }
}

/// Answer 403 to a caller that was not let in, and give the routes the address and caller of one
/// that was.
async fn gate(
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<Peer>,
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if !peer.admitted {
        return axum::response::IntoResponse::into_response(axum::http::StatusCode::FORBIDDEN);
    }
    request.extensions_mut().insert(crate::server::Listener::Tailnet(peer.id));
    request.extensions_mut().insert(axum::extract::ConnectInfo(peer.addr));
    request.extensions_mut().insert(peer);
    next.run(request).await
}

/// Where one session's accepted connections go.
#[derive(Clone)]
struct Door {
    state: Arc<AppState>,
    api: LocalApi,
    certificate: Arc<Certificate>,
    ready: mpsc::Sender<(Conn, Peer)>,
    cut: CancellationToken,
}

impl Door {
    /// Name the caller, complete TLS and hand the connection to the routes.
    async fn enter(self, conn: UnixStream, ip: IpAddr, addr: SocketAddr, id: u64, slot: Slot) {
        let who = get(&self.api, format!("/localapi/v0/whois?addr={ip}"), API_WAIT).await;
        // Fails closed: a connection nobody can be named for is dropped.
        let caller = match who.and_then(|json| caller(&json)) {
            Ok(caller) => caller,
            Err(e) => return tracing::warn!(%ip, error = %e, "tailnet connection refused: cannot name its caller"),
        };
        let own = match status(&self.api).await {
            Ok(status) => status.own(),
            Err(e) => return tracing::warn!(%ip, error = %e, "tailnet connection refused: cannot read the node's owner"),
        };
        let Ok(acceptor) = self.certificate.acceptor().await else { return };
        let io = match tokio::time::timeout(HANDSHAKE_WAIT, acceptor.accept(conn)).await {
            Ok(Ok(io)) => io,
            Ok(Err(e)) => return tracing::warn!(%ip, error = %e, "tailnet tls handshake failed"),
            Err(_) => return tracing::warn!(%ip, "tailnet tls handshake timed out"),
        };
        let cut = self.cut.child_token();
        let admitted = {
            // Registered under the same lock `recheck` takes, and judged by the list as it is now.
            let mut open = self.state.tailnet.open.lock().unwrap();
            let verdict = admit(&own, &caller, &self.state.tailnet_allow());
            match verdict {
                Ok(()) => {
                    tracing::info!(%ip, login = %caller.login, node = %caller.name, "tailnet connection admitted");
                    open.insert(id, (caller.clone(), own, cut.clone()));
                }
                Err(why) => tracing::warn!(%ip, login = %caller.login, node = %caller.name, why, "tailnet connection refused"),
            }
            verdict.is_ok()
        };
        if !admitted {
            // Its slot comes back whatever it sends, or does not.
            let cut = cut.clone();
            tokio::spawn(async move {
                tokio::time::sleep(HANDSHAKE_WAIT).await;
                cut.cancel();
            });
        }
        let conn = Conn {
            io,
            read_cut: Box::pin(cut.clone().cancelled_owned()),
            write_cut: Box::pin(cut.cancelled_owned()),
            slot,
            state: self.state.clone(),
            id,
        };
        let _ = self.ready.send((conn, Peer { id, addr, caller, admitted })).await;
    }
}

async fn status(api: &LocalApi) -> anyhow::Result<Status> {
    let json = get(api, "/localapi/v0/status?peers=false".into(), API_WAIT).await?;
    Ok(serde_json::from_slice(&json)?)
}

/// Serve the routes on the node's port until `stop`.
async fn serve(state: Arc<AppState>, node: &Node, api: LocalApi, domain: String, stop: CancellationToken) -> anyhow::Result<()> {
    let certificate = Arc::new(Certificate { state: state.clone(), api: api.clone(), domain, kept: Default::default() });
    let listener = node.listen(PORT).context("cannot listen on the tailnet")?;
    let (accepted, mut arrivals) = mpsc::channel::<(OwnedFd, String)>(16);
    let ending = stop.clone();
    // libtailscale's accept blocks, so it has a thread; it looks for `stop` twice a second.
    let accepting = std::thread::Builder::new().name("tailnet-accept".into()).spawn(move || {
        while !ending.is_cancelled() {
            match listener.accept(Duration::from_millis(500)) {
                Ok(Some(next)) => {
                    if accepted.blocking_send(next).is_err() {
                        return;
                    }
                }
                Ok(None) => {}
                Err(e) => return tracing::error!(error = %e, "tailnet accept failed"),
            }
        }
    })?;
    let (ready, incoming) = mpsc::channel(16);
    let app = crate::server::app(state.clone(), crate::server::Listener::Tailnet(0));
    let app = crate::remote::limited(app, &state).layer(axum::middleware::from_fn(gate));
    let routes = tokio::spawn(crate::server::serve_heads_in_time(
        TailnetListener { ready: incoming },
        app,
        state.links.clone(),
        |peer| peer,
        |peer: &Peer| crate::server::Listener::Tailnet(peer.id),
    ));
    let door = Door { state: state.clone(), api, certificate: certificate.clone(), ready, cut: stop.clone() };
    let ending = stop.clone();
    tokio::spawn(async move {
        // The first certificate is ordered now, so the first caller does not wait for it.
        tokio::select! {
            _ = ending.cancelled() => {}
            _ = certificate.acceptor() => {}
        }
    });
    let slots = Slots::default();
    // Connections are told apart by `SocketAddr` and the tailnet gives no port, so each gets one.
    let mut count: u64 = 0;
    loop {
        let (fd, from) = tokio::select! {
            _ = stop.cancelled() => break,
            next = arrivals.recv() => match next {
                Some(next) => next,
                None => break,
            },
        };
        count += 1;
        let conn = std::os::unix::net::UnixStream::from(fd);
        let opened = conn.set_nonblocking(true).and_then(|()| UnixStream::from_std(conn));
        let (conn, ip) = match (opened, from.parse::<IpAddr>()) {
            (Ok(conn), Ok(ip)) => (conn, ip),
            (opened, ip) => {
                tracing::warn!(%from, socket = ?opened.err(), address = ?ip.err(), "tailnet connection dropped");
                continue;
            }
        };
        let Some(place) = slots.take(ip) else { continue };
        let addr = SocketAddr::new(ip, (count % 65_535) as u16 + 1);
        let (door, ending) = (door.clone(), stop.clone());
        tokio::spawn(async move {
            tokio::select! {
                _ = ending.cancelled() => {}
                _ = async {
                    if let Some(slot) = place.await {
                        door.enter(conn, ip, addr, count, slot).await;
                    }
                } => {}
            }
        });
    }
    let ended = stop.is_cancelled();
    stop.cancel();
    drop(arrivals);
    let _ = tokio::task::spawn_blocking(move || accepting.join()).await;
    routes.abort();
    anyhow::ensure!(ended, "the tailnet listener closed");
    Ok(())
}

/// The descriptor tsnet writes its log to: one pipe for the process, read into wheeld's log.
fn log_pipe() -> std::io::Result<OwnedFd> {
    static WRITE: std::sync::OnceLock<OwnedFd> = std::sync::OnceLock::new();
    if WRITE.get().is_none() {
        let (read, write) = std::io::pipe()?;
        std::thread::Builder::new().name("tailnet-log".into()).spawn(move || {
            for line in std::io::BufReader::new(read).lines().map_while(Result::ok) {
                tracing::debug!(target: "wheeld::tailnet::tsnet", "{}", without_login_link(&line));
            }
        })?;
        let _ = WRITE.set(OwnedFd::from(write));
    }
    let shared = WRITE.get().expect("set above");
    // SAFETY: duplicating an open descriptor; the copy is owned here.
    let copy = unsafe { libc::fcntl(shared.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
    if copy < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `copy` is a new descriptor nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(copy) })
}

/// A login link admits whoever follows it to the node, so no log holds one.
fn without_login_link(line: &str) -> String {
    line.split(' ')
        .map(|word| if word.contains("/a/") && word.contains("http") { "<login link>" } else { word })
        .collect::<Vec<_>>()
        .join(" ")
}

/// One node from start to `stop`.
async fn session(state: Arc<AppState>, dir: PathBuf, name: String, stop: CancellationToken) -> anyhow::Result<()> {
    std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700).create(&dir)?;
    let (node, api) = tokio::task::spawn_blocking(move || {
        let node = Node::new(&dir, &name, None, log_pipe()?)?;
        tracing::info!(%name, dir = %dir.display(), "tailnet node starting");
        node.start()?;
        let api = node.local_api()?;
        std::io::Result::Ok((node, api))
    })
    .await??;
    report(&state, |t| *t.cert.lock().unwrap() = Cert::Waiting);
    let node = Arc::new(node);
    let mut serving: Option<tokio::task::JoinHandle<anyhow::Result<()>>> = None;
    let ran = async {
        let mut changes = watch(&api).await?;
        loop {
            match status(&api).await {
                Ok(now) => {
                    let info = now.info();
                    let running = info.state == TailnetState::Running;
                    report(&state, |t| t.set(info));
                    if serving.is_none() && running {
                        let (state, node, api, stop) = (state.clone(), node.clone(), api.clone(), stop.clone());
                        let domain = now.domain().unwrap_or_default().to_string();
                        serving = Some(tokio::spawn(async move { serve(state, &node, api, domain, stop).await }));
                    }
                }
                // One slow answer must not close every open connection; the next change asks again.
                Err(e) => tracing::warn!(error = %e, "cannot read the tailnet node's status"),
            }
            tokio::select! {
                _ = stop.cancelled() => return anyhow::Ok(()),
                line = changes.next_line() => {
                    line?.context("the node's notification stream ended")?;
                }
                ended = async { serving.as_mut().expect("guarded").await }, if serving.is_some() => {
                    serving = None;
                    ended??;
                    return Ok(());
                }
            }
        }
    }
    .await;
    // A child of the supervisor's token: ending the session here does not read as the setting off.
    stop.cancel();
    if let Some(serving) = serving {
        let _ = serving.await;
    }
    // Closing the node waits on its own goroutines.
    let _ = tokio::task::spawn_blocking(move || drop(node)).await;
    ran
}

/// How long a node that failed stays down before it is started again.
const RESTART_AFTER: Duration = Duration::from_secs(30);

/// Keep a node up until `stop`, starting it again [`RESTART_AFTER`] one that failed.
async fn keep(state: Arc<AppState>, dir: PathBuf, name: String, stop: CancellationToken) {
    while !stop.is_cancelled() {
        report(&state, |t| t.set(TailnetInfo { state: TailnetState::Starting, ..Default::default() }));
        if let Err(e) = session(state.clone(), dir.clone(), name.clone(), stop.child_token()).await {
            report(&state, |t| t.failed(format!("{e:#}")));
        }
        tokio::select! {
            _ = stop.cancelled() => {}
            _ = tokio::time::sleep(RESTART_AFTER) => {}
        }
    }
}

/// Follow `server.tailnet.enabled` for as long as wheeld runs: start a node when it turns on and
/// close it, connections and all, when it turns off.
pub fn start(state: &Arc<AppState>, support: &Path) {
    let state = state.clone();
    let dir = support.join("tailnet");
    // Subscribed before the first read, so no change falls between them.
    let mut changes = state.global.subscribe();
    tokio::spawn(async move {
        let mut running: Option<(CancellationToken, tokio::task::JoinHandle<()>)> = None;
        loop {
            match (state.tailnet_enabled(), running.is_some()) {
                (true, false) => {
                    let name = node_name(&state.instance_name(), &crate::remote::hostname().unwrap_or_default());
                    let stop = CancellationToken::new();
                    let task = tokio::spawn(keep(state.clone(), dir.clone(), name, stop.clone()));
                    running = Some((stop, task));
                }
                (false, true) => {
                    if let Some((stop, task)) = running.take() {
                        stop.cancel();
                        let _ = task.await;
                    }
                    tracing::info!("tailnet node stopped");
                    report(&state, |t| t.set(TailnetInfo::default()));
                }
                (true, true) => state.tailnet.recheck(&state.tailnet_allow()),
                (false, false) => report(&state, |t| t.set(TailnetInfo::default())),
            }
            loop {
                match changes.recv().await {
                    Ok(ServerMsg::Settings { .. }) | Err(broadcast::error::RecvError::Lagged(_)) => break,
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_waits_for_the_certificate() {
        let tailnet = Tailnet::default();
        let url = Some("https://node.example".to_string());
        tailnet.set(TailnetInfo { state: TailnetState::Running, url: url.clone(), ..Default::default() });
        assert_eq!(tailnet.info().state, TailnetState::Starting);
        assert_eq!(tailnet.info().url, url);
        *tailnet.cert.lock().unwrap() = Cert::Ready;
        assert_eq!(tailnet.info().state, TailnetState::Running);
        *tailnet.cert.lock().unwrap() = Cert::Failed("no certificate".into());
        assert_eq!(tailnet.info().state, TailnetState::Failed);
    }

    fn person(user: i64, login: &str) -> Caller {
        Caller { node: "n1".into(), user, login: login.into(), ..Default::default() }
    }

    #[test]
    fn only_the_owner_and_listed_logins_are_admitted() {
        let own = Own { user: 7, tagged: false };
        let allow = vec!["friend@example.com".to_string()];
        assert!(admit(&own, &person(7, "me@example.com"), &[]).is_ok());
        assert!(admit(&own, &person(8, "other@example.com"), &allow).is_err());
        assert!(admit(&own, &person(8, "Friend@Example.com"), &allow).is_ok());
        let tagged = Caller { tagged: true, ..person(7, "friend@example.com") };
        assert!(admit(&own, &tagged, &allow).is_err());
        let server = Own { user: 7, tagged: true };
        assert!(admit(&server, &person(7, "me@example.com"), &[]).is_err());
        assert!(admit(&server, &person(8, "friend@example.com"), &allow).is_ok());
        assert!(admit(&Own::default(), &person(0, ""), &["".to_string()]).is_err());
    }

    #[test]
    fn the_node_is_named_for_its_instance_and_short_hostname() {
        assert_eq!(node_name("wheel", "Pierces-MacBook.local"), "wheel-pierces-macbook");
        assert_eq!(node_name("wheel-dev", "dev box"), "wheel-dev-dev-box");
        assert_eq!(node_name("wheel", ""), "wheel");
    }

    #[test]
    fn status_maps_to_what_wheel_reports() {
        let read = |json: &str| serde_json::from_str::<Status>(json).unwrap().info();
        assert_eq!(read(r#"{"BackendState":"NoState"}"#).state, TailnetState::Starting);
        let login = read(r#"{"BackendState":"NeedsLogin","AuthURL":"https://login.tailscale.com/a/x"}"#);
        assert_eq!(login.state, TailnetState::NeedsLogin);
        assert_eq!(login.login_url.as_deref(), Some("https://login.tailscale.com/a/x"));
        let up = read(r#"{"BackendState":"Running","CertDomains":["wheel-m.tail1.ts.net"]}"#);
        assert_eq!(up.url.as_deref(), Some("https://wheel-m.tail1.ts.net"));
        let bare = read(r#"{"BackendState":"Running","CertDomains":null}"#);
        assert_eq!(bare.state, TailnetState::Failed);
        assert!(bare.problem.is_some());
    }

    #[test]
    fn whois_names_the_node_and_whether_it_is_tagged() {
        let who = caller(br#"{"Node":{"StableID":"nA","ComputedName":"phone","User":7},"UserProfile":{"LoginName":"me@example.com"}}"#).unwrap();
        assert_eq!((who.node.as_str(), who.user, who.tagged), ("nA", 7, false));
        let tagged = caller(br#"{"Node":{"StableID":"nB","Tags":["tag:ci"]},"UserProfile":{}}"#).unwrap();
        assert!(tagged.tagged);
        assert!(caller(br#"{"Node":{"StableID":""},"UserProfile":{}}"#).is_err());
    }

    #[test]
    fn a_login_link_never_reaches_the_log() {
        let line = without_login_link("go to: https://login.tailscale.com/a/abc123 now");
        assert_eq!(line, "go to: <login link> now");
    }
}
