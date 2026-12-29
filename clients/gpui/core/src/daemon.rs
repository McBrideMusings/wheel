//! The connection to wheeld: one thread owns the WebSocket, reads frames into a channel and
//! writes whatever the client queued. The same socket the `wheel` CLI and the Swift clients use,
//! and the same wire types: every frame is a `ServerMsg` or a `ClientMsg` of the proto crate.
use anyhow::{Context as _, Result};
use futures::channel::mpsc as fmpsc;
use serde::Deserialize;
use std::{net::TcpStream, path::PathBuf, sync::mpsc, time::Duration};
use tungstenite::{Message, WebSocket, stream::MaybeTlsStream};
use wheel_proto::{ClientMsg, ServerMsg};

/// Where wheeld listens and the token it wants.
#[derive(Clone, Debug)]
pub struct Endpoint {
    /// `ws://host:port/ws?token=…`, or `wss://…` for a paired remote wheeld.
    pub ws: String,
    pub token: String,
    url: String,
    token_file: PathBuf,
    /// The bundled wheeld this endpoint names, when it came from the bundle and not from a URL:
    /// the window's server control is its launch agent (`crate::server::Control::for_service`).
    pub service: Option<crate::server::Service>,
    /// A remote wheeld: its id, as `status.host.id` reports it, and how it is reached. None for
    /// the local wheeld.
    pub remote: Option<Remote>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Remote {
    pub id: String,
    /// The certificate pinned for the https route; empty for ssh, whose tunnel is plain loopback,
    /// and for a tailnet node, whose certificate gets the ordinary checks.
    pub fingerprint: String,
    pub route: wheel_proto::hosts::Route,
}
/// What the app calls the local wheeld until its `status` names it.
pub const LOCAL: &str = "local";
impl Endpoint {
    /// `url` is the daemon's WebSocket URL; the token comes from `token_file`.
    pub fn new(url: &str, token_file: &PathBuf) -> Result<Self> {
        let token = std::fs::read_to_string(token_file).with_context(|| format!("reading {}", token_file.display()))?.trim().to_owned();
        Ok(Self { ws: format!("{url}?token={token}"), token, url: url.to_owned(), token_file: token_file.clone(), service: None, remote: None })
    }
    /// The bundled service's endpoint; `token_file` overrides the service's own (`WHEEL_TOKEN_FILE`).
    pub fn for_service(service: crate::server::Service, token_file: Option<PathBuf>) -> Result<Self> {
        let mut endpoint = Self::new(&service.url(), &token_file.unwrap_or_else(|| service.token_file()))?;
        endpoint.service = Some(service);
        Ok(endpoint)
    }
    /// A paired remote wheeld at `url` (`wss://…/ws`), reached with `credential` over TLS that
    /// trusts only the certificate whose SHA-256 is `fingerprint`.
    pub fn remote(url: &str, id: &str, credential: &str, fingerprint: &str) -> Self {
        Self {
            ws: format!("{url}?token={credential}"),
            token: credential.to_owned(),
            url: url.to_owned(),
            token_file: PathBuf::new(),
            service: None,
            remote: Some(Remote { id: id.to_owned(), fingerprint: fingerprint.to_ascii_lowercase(), route: wheel_proto::hosts::Route::Https }),
        }
    }
    /// The tailnet node at `url` (`https://<node>.<tailnet>.ts.net`), reached with `credential`
    /// over TLS with ordinary certificate checks; None when `url` is not a tailnet address.
    pub fn tailnet(url: &str, id: &str, credential: &str) -> Option<Self> {
        Some(Self {
            ws: format!("{}?token={credential}", wheel_proto::hosts::Route::tailnet_socket(url)?),
            token: credential.to_owned(),
            url: url.to_owned(),
            token_file: PathBuf::new(),
            service: None,
            remote: Some(Remote { id: id.to_owned(), fingerprint: String::new(), route: wheel_proto::hosts::Route::Tailnet }),
        })
    }
    /// A host at an ssh:// address, before its tunnel is open: the connection's thread opens it
    /// (`crate::ssh::open`) and dials the endpoint that names the tunnel's port.
    pub fn ssh(url: &str, id: &str) -> Self {
        Self::through_tunnel(url, id, 0, "")
    }
    /// The wheeld at ssh:// address `url`, reached through a tunnel on loopback `port`.
    pub fn through_tunnel(url: &str, id: &str, port: u16, token: &str) -> Self {
        Self {
            ws: format!("ws://127.0.0.1:{port}/ws?token={token}"),
            token: token.to_owned(),
            url: url.to_owned(),
            token_file: PathBuf::new(),
            service: None,
            remote: Some(Remote { id: id.to_owned(), fingerprint: String::new(), route: wheel_proto::hosts::Route::Ssh }),
        }
    }
    /// Whether wheeld takes this connection for one of its own machine's, which alone may change
    /// its devices and tailnet node: a local token, directly or through the ssh tunnel.
    pub fn manages(&self) -> bool {
        self.remote.as_ref().is_none_or(|r| r.route == wheel_proto::hosts::Route::Ssh)
    }
    /// The key the app holds this wheeld's connection under: the remote's id, else [`LOCAL`].
    pub fn server(&self) -> &str {
        self.remote.as_ref().map_or(LOCAL, |r| r.id.as_str())
    }
    /// A picture or video from this wheeld's machine, over HTTP with the socket's token and
    /// certificate trust. Blocks until answered, so it runs off the window's thread.
    pub fn fetch(&self, ask: &wheel_proto::fetch::Ask) -> Result<wheel_proto::fetch::Reply, String> {
        fetch(&self.ws, self.pin(), &self.token, ask)
    }
    /// A link wheeld signs to the file `ask` names, which streams it with no token: the reply's
    /// body is its path on [`Endpoint::http_base`]. Blocks until answered.
    pub fn link(&self, ask: &wheel_proto::fetch::Ask) -> Result<wheel_proto::fetch::Reply, String> {
        let config = tls(&self.ws, self.pin()).map_err(|e| e.to_string())?;
        wheel_proto::fetch::link_blocking(&self.ws, self.pin(), config, &self.token, ask)
    }
    /// This wheeld's HTTP address, `http://host:port` or `https://host:port`, from its socket's.
    pub fn http_base(&self) -> String {
        let (scheme, rest) = match self.ws.split_once("://") {
            Some(("wss", rest)) => ("https", rest),
            Some((_, rest)) => ("http", rest),
            None => ("http", self.ws.as_str()),
        };
        format!("{scheme}://{}", rest.split(['/', '?']).next().unwrap_or_default())
    }
    /// The bytes wheeld serves at `target`, a path of its own. Blocks until answered.
    pub fn get(&self, target: &str) -> Result<wheel_proto::fetch::Reply, String> {
        let config = tls(&self.ws, self.pin()).map_err(|e| e.to_string())?;
        wheel_proto::fetch::get_target_blocking(&self.ws, self.pin(), config, &self.token, target)
    }
    /// Send `write` to this wheeld, secured as its socket is. Blocks until answered.
    pub fn put(&self, write: wheel_proto::fetch::Put) -> Result<wheel_proto::fetch::Reply, String> {
        let config = tls(&self.ws, self.pin()).map_err(|e| e.to_string())?;
        wheel_proto::fetch::put_blocking(&self.ws, self.pin(), config, &self.token, write)
    }
    /// The certificate pinned for this wheeld, when it has one.
    pub fn pin(&self) -> Option<&str> {
        self.remote.as_ref().map(|r| r.fingerprint.as_str()).filter(|f| !f.is_empty())
    }
    /// This wheeld as a page or a file is read from it.
    pub fn daemon(&self) -> crate::native::Daemon {
        crate::native::Daemon { ws: self.ws.clone(), token: self.token.clone(), pin: self.pin().map(str::to_owned), server: self.remote.as_ref().map(|r| r.id.clone()) }
    }
    /// The address without the token, for a log line.
    pub fn url(&self) -> &str {
        &self.url
    }
    pub fn token_file(&self) -> &std::path::Path {
        &self.token_file
    }
    /// The same endpoint with its credential read again, so a reconnect never reuses old text:
    /// wheeld writes a new token when it starts without one, and a remote paired again (after
    /// `wheel remote revoke`, or with a new certificate) has a new credential and fingerprint in
    /// the server list and the Keychain. A remote whose last attempt never came up (`advance`)
    /// moves on to its next address (ADR-0062).
    pub fn reread(&self, advance: bool) -> Result<Self> {
        if let Some(remote) = &self.remote {
            let list = crate::servers::load(&crate::servers::default_file());
            let server = list.iter().find(|s| s.id == remote.id).ok_or_else(|| anyhow::anyhow!("server {} is no longer paired", remote.id))?;
            anyhow::ensure!(server.enabled, "server {} is turned off", remote.id);
            return crate::servers::endpoint(server, advance.then_some(self.url.as_str()));
        }
        let mut endpoint = Self::new(&self.url, &self.token_file)?;
        endpoint.service = self.service.clone();
        Ok(endpoint)
    }
}

/// What the CLI defaults to when no URL or token file is given.
pub fn default_url() -> String {
    std::env::var("WHEEL_URL").unwrap_or_else(|_| "ws://127.0.0.1:7420/ws".into())
}
pub fn default_token_file() -> PathBuf {
    std::env::var_os("WHEEL_TOKEN_FILE").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support/wheel/token")
    })
}

/// A `ClientMsg` as one text frame.
pub fn frame(message: &ClientMsg) -> String {
    serde_json::to_string(message).expect("a ClientMsg serializes")
}

pub type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

/// How long reaching a wheeld may take, the TCP connect and the TLS and WebSocket handshakes
/// each.
const REMOTE_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// How long a wheeld that took the socket has to answer the first `status` before it is dialled again.
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);

/// How the connection to the wheeld at `ws` is secured, by the three ways an address is reached
/// (ADR-0062): a paired wheeld over TLS that trusts only `pin`, a tailnet node over TLS with the
/// ordinary certificate checks, and this machine (the local wheeld, or an ssh forward's local
/// end) in the clear. Anything else would send the credential to a host nothing vouches for, so
/// it is refused, naming the host.
fn tls(ws: &str, pin: Option<&str>) -> Result<Option<rustls::ClientConfig>> {
    use wheel_proto::hosts::{host_of, Route};
    let host = host_of(ws).unwrap_or_default();
    let secure = ws.split_once("://").is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("wss"));
    let here = host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
    match (pin, secure) {
        (Some(pin), true) => Ok(Some(wheel_proto::tls::pinned(pin).context("the pinned TLS configuration")?)),
        (None, true) if Route::of(ws) == Some(Route::Tailnet) => Ok(Some(wheel_proto::tls::public().context("the TLS configuration")?)),
        (None, false) if here => Ok(None),
        (None, true) => anyhow::bail!("no certificate is pinned for {host}; pair with it again"),
        (_, false) => anyhow::bail!("{host} is not reached over TLS; pair with it again"),
    }
}

/// `GET /file` on the wheeld whose `/ws` URL is `ws`, secured as its socket is.
pub fn fetch(ws: &str, pin: Option<&str>, token: &str, ask: &wheel_proto::fetch::Ask) -> Result<wheel_proto::fetch::Reply, String> {
    let config = tls(ws, pin).map_err(|e| e.to_string())?;
    wheel_proto::fetch::get_blocking(ws, pin, config, token, ask)
}

/// A web page's request on the wheeld whose `/ws` URL is `ws`, secured as its socket is.
pub fn send(ws: &str, pin: Option<&str>, token: &str, request: wheel_proto::fetch::PageRequest, stopped: &wheel_proto::fetch::Stopped, on: impl FnMut(wheel_proto::fetch::Streamed)) -> Result<(), String> {
    let config = tls(ws, pin).map_err(|e| e.to_string())?;
    wheel_proto::fetch::send_blocking(ws, pin, config, token, request, stopped, on)
}

/// The socket, connected and blocking (the connection thread makes it non-blocking and sleeps in
/// `poll` on it and its wake pipe). `pin` reaches a remote wheeld over
/// TLS that trusts only that certificate.
pub fn socket(url: &str, pin: Option<&str>) -> Result<Socket> {
    // An error names the address, never the token in its query.
    let shown = url.split('?').next().unwrap_or(url);
    use tungstenite::client::IntoClientRequest as _;
    let request = url.into_client_request().with_context(|| format!("{shown} is not a WebSocket URL"))?;
    let host = request.uri().host().unwrap_or_default().trim_matches(['[', ']']).to_owned();
    let secure = request.uri().scheme_str() == Some("wss");
    let port = request.uri().port_u16().unwrap_or(if secure { 443 } else { 80 });
    // A blackholed address, a stalled handshake or an ssh tunnel whose far end went quiet must not
    // hold this server's connection thread (every window on it waits on that thread) for the
    // OS's minute-long defaults.
    let addresses: Vec<_> = std::net::ToSocketAddrs::to_socket_addrs(&(host.as_str(), port)).with_context(|| format!("resolving {shown}"))?.collect();
    let mut last = None;
    let stream = addresses
        .iter()
        .find_map(|address| TcpStream::connect_timeout(address, REMOTE_CONNECT_TIMEOUT).map_err(|e| last = Some(e)).ok())
        .ok_or_else(|| match last {
            Some(error) => anyhow::anyhow!("connecting to wheeld at {shown}: {error}"),
            None => anyhow::anyhow!("{shown} resolves to no address"),
        })?;
    stream.set_read_timeout(Some(REMOTE_CONNECT_TIMEOUT))?;
    stream.set_write_timeout(Some(REMOTE_CONNECT_TIMEOUT))?;
    // A wheeld that vanishes without closing (sleep, a network switch) is found by the kernel's
    // keepalive, which errors the socket and wakes the poll below: the window then reads Down.
    wheel_proto::net::keep_alive(&stream).with_context(|| format!("keepalive on {shown}"))?;
    let config = tls(url, pin)?;
    let failed = |e: tungstenite::HandshakeError<_>| match &e {
        tungstenite::HandshakeError::Failure(tungstenite::Error::Http(reply)) => {
            let text = match wheel_proto::hosts::refusal(reply.body().as_deref()) {
                Some(why) => format!("wheeld at {shown} refused: {why}"),
                None => format!("connecting to wheeld at {shown}: {e}"),
            };
            anyhow::Error::new(Refused { status: reply.status().as_u16(), text })
        }
        _ => anyhow::anyhow!("connecting to wheeld at {shown}: {e}"),
    };
    let limits = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(wheel_proto::net::MAX_WS_MESSAGE))
        .max_frame_size(Some(wheel_proto::net::MAX_WS_MESSAGE));
    let ws = match config {
        None => tungstenite::client::client_with_config(request, MaybeTlsStream::Plain(stream), Some(limits)).map_err(|e| failed(e))?.0,
        Some(config) => {
            let connector = tungstenite::Connector::Rustls(std::sync::Arc::new(config));
            tungstenite::client_tls_with_config(request, stream, Some(limits), Some(connector)).map_err(|e| failed(e))?.0
        }
    };
    let stream = tcp(&ws).ok_or_else(|| anyhow::anyhow!("wheeld at {shown} is neither a plain nor a TLS socket"))?;
    // The handshake's timeouts end with it; the connection thread polls a non-blocking socket.
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    // Keystrokes and replies are small frames: Nagle's coalescing would only hold them back.
    stream.set_nodelay(true)?;
    Ok(ws)
}

/// wheeld answered the handshake with an HTTP error: `status` 401 means it refused the credential.
#[derive(Debug)]
pub struct Refused {
    pub status: u16,
    text: String,
}
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}
impl std::error::Error for Refused {}

/// The TCP socket under a plain or TLS WebSocket.
pub(crate) fn tcp(ws: &Socket) -> Option<&TcpStream> {
    match ws.get_ref() {
        MaybeTlsStream::Plain(stream) => Some(stream),
        MaybeTlsStream::Rustls(stream) => Some(&stream.sock),
        _ => None,
    }
}

/// Why a socket to `endpoint` did not open, after the one repair it gets: a tailnet node that
/// refuses the credential (revoked and allowed back, or never stored) has `enroll` give a fresh one
/// to the machine Tailscale vouches for (`servers::enroll_tailnet`), and the next round reads it.
fn unopened(error: &anyhow::Error, endpoint: &Endpoint, enroll: impl FnOnce(&str, &str) -> Result<()>) -> String {
    let refused = error.downcast_ref::<Refused>().is_some_and(|r| r.status == 401);
    match endpoint.remote.as_ref().filter(|r| refused && r.route == wheel_proto::hosts::Route::Tailnet) {
        Some(remote) => match enroll(&remote.id, endpoint.url()) {
            Ok(()) => format!("{error:#}; enrolled again"),
            Err(again) => format!("{error:#}; enrolling again failed: {again:#}"),
        },
        // A pinned address has one credential, which only pairing again replaces.
        None if refused && endpoint.remote.as_ref().is_some_and(|r| r.route == wheel_proto::hosts::Route::Https) => PAIR_AGAIN.to_owned(),
        None => format!("{error:#}"),
    }
}

/// What a subscriber hands the connection thread.
enum Out {
    Frame(u32, String),
    /// Subscriber `n`'s answer to render `id`: `body` (a PNG, or a movie with `film`'s frames and
    /// milliseconds) goes to wheeld as `PUT /render/<id>`; a refusal goes back through `back`.
    Put { n: u32, id: u64, film: Option<(u64, u64)>, body: Vec<u8>, back: Outbox },
    /// One picture of feed `id`, `PUT /feed-picture/<id>`; `done` hears whether to go on.
    Feed { id: u64, query: String, body: Vec<u8>, done: futures::channel::oneshot::Sender<bool> },
    /// The last is set for the server directory's subscription.
    Join(u32, fmpsc::UnboundedSender<Event>, bool),
    Leave(u32),
    /// Close the socket and read the server list again: its server was taken off the app's
    /// list, so the connection waits, every subscriber still joined, until it is listed again.
    Close(String),
    /// Dial now instead of at the end of the pause, and report how that goes.
    Retry,
}

/// Where one subscriber (a window, the menu bar) queues frames for wheeld. Each one also wakes the
/// connection thread, which otherwise sleeps until wheeld sends something.
#[derive(Clone)]
pub struct Outbox {
    frames: mpsc::Sender<Out>,
    /// None for an outbox no connection reads ([`Outbox::detached`]).
    wake: Option<std::sync::Arc<std::os::unix::net::UnixStream>>,
    /// The subscriber's index on its connection (`crate::route`).
    n: u32,
}

impl Outbox {
    pub fn send(&self, text: String) -> Result<(), mpsc::SendError<String>> {
        self.put(Out::Frame(self.n, text)).map_err(|e| match e.0 {
            Out::Frame(_, text) => mpsc::SendError(text),
            _ => mpsc::SendError(String::new()),
        })
    }

    /// Answer wheeld's render `id` with `body`, a PNG (or with `film`, a movie and its frames and
    /// milliseconds): the bytes go over HTTP, never in a socket frame. When they cannot be
    /// delivered, wheeld hears `render_refused` with why.
    pub fn put_render(&self, id: u64, film: Option<(u64, u64)>, body: Vec<u8>) {
        let _ = self.put(Out::Put { n: self.n, id, film, body, back: self.clone() });
    }

    /// Send feed `id` its next picture, a JPEG labelled by `query`. The answer is false once
    /// wheeld takes no more.
    pub fn put_feed_picture(&self, id: u64, query: String, body: Vec<u8>) -> futures::channel::oneshot::Receiver<bool> {
        let (done, answer) = futures::channel::oneshot::channel();
        let _ = self.put(Out::Feed { id, query, body, done });
        answer
    }

    /// This subscriber is done: what only it held on wheeld (an agent stream, a feed, a process
    /// watch) is let go, and nothing more reaches it.
    pub fn leave(&self) {
        let _ = self.put(Out::Leave(self.n));
    }

    /// A link that is down is dialled at once; a try that fails is told as `Failed`.
    pub fn retry(&self) {
        let _ = self.put(Out::Retry);
    }

    fn put(&self, out: Out) -> Result<(), mpsc::SendError<Out>> {
        self.frames.send(out)?;
        // Non-blocking: a full pipe already holds a wake-up the thread has not read.
        if let Some(wake) = &self.wake {
            let _ = std::io::Write::write(&mut &**wake, &[1]);
        }
        Ok(())
    }

    /// An outbox with no connection behind it, and the frames sent to it: for a client a test
    /// drives without wheeld.
    pub fn detached() -> (Self, mpsc::Receiver<String>) {
        let (frames, sent) = mpsc::channel::<Out>();
        let (texts, read) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(out) = sent.recv() {
                if let Out::Frame(_, text) = out
                    && texts.send(text).is_err()
                {
                    return;
                }
            }
        });
        (Self { frames, wake: None, n: 1 }, read)
    }
}

/// A subscriber's side of the connection: what it hears, in order.
pub type Events = fmpsc::UnboundedReceiver<Event>;

/// What the connection tells a subscriber, in order.
#[derive(Debug)]
pub enum Event {
    /// A frame from wheeld, boxed: a `status` reply is large and the other events are not.
    Message(Box<ServerMsg>),
    /// A socket is open and wheeld answered `status` at this client's compatibility level. The
    /// endpoint carries the token read for this attempt.
    Up(Box<Endpoint>),
    /// The socket closed or could not open; the connection retries on its own. Sent once until
    /// the cause changes or the link comes up.
    Down(String),
    /// A try to open the link failed, and why: the socket never came up. Sent once an outage, after
    /// `Down`, and again after each [`Outbox::retry`].
    Failed(String),
    /// wheeld answered at another compatibility level (`compat`), so its frames are not read.
    Incompatible { server: u32, client: u32 },
    /// A frame was not sent because its op is not one wheeld listed: a feature sent it without
    /// checking `Offer::has` first. The connection answers the request itself with an `error`
    /// carrying `req`, as wheeld would.
    Refused { op: String },
    /// wheeld's `render_pane` `id` that no window draws now: this subscriber draws `pane` alone,
    /// in a window nobody sees, and answers it (`rendered` or `render_refused` with this `id`).
    DrawAlone { id: u64, pane: String, full: bool },
    /// wheeld's `inspect_pane` `id`: this subscriber runs `action` on `pane` in whichever of the
    /// app's windows holds its page, or in a page nobody sees, and answers it.
    Inspect { id: u64, pane: String, action: String, arg: Option<String> },
}

/// A window's events, held from `Up` until the `status` that follows it (or the link going down)
/// so the window applies them in one update: no frame draws the empty state between them.
#[derive(Default)]
pub struct UpBatch {
    held: Vec<Event>,
}
impl UpBatch {
    /// Takes `event`; returns the events to deliver now, in order (none while holding).
    pub fn take(&mut self, event: Event) -> Vec<Event> {
        if self.held.is_empty() && !matches!(event, Event::Up(_)) {
            return vec![event];
        }
        let ends = matches!(&event, Event::Message(m) if matches!(m.as_ref(), ServerMsg::Status { .. })) || matches!(event, Event::Down(_) | Event::Incompatible { .. });
        self.held.push(event);
        if ends { std::mem::take(&mut self.held) } else { vec![] }
    }
}

/// Why a paired wheeld is down when it refuses this app's credential (revoked, or unused for too
/// long): it is not dialled with that credential again.
pub const PAIR_AGAIN: &str = "wheeld no longer accepts this device; pair with it again";

/// Pause between attempts: doubles from the first to the last, then stays.
const BACKOFF: [Duration; 4] = [Duration::from_millis(250), Duration::from_millis(500), Duration::from_secs(1), Duration::from_secs(2)];

/// One wheeld's connection, which every window showing that wheeld's sessions subscribes to.
#[derive(Clone)]
pub struct Connection {
    hub: Outbox,
    next: std::sync::Arc<std::sync::atomic::AtomicU32>,
}
impl Connection {
    /// Connect and ask for the layout; wheeld then broadcasts every change. When the socket
    /// closes, a daemon restart for instance, the connection reads the token file again and
    /// retries with a growing pause until wheeld answers, then asks for the layout again.
    /// A frame sent while the link is not up is dropped, so a view sends only while it is `Up`.
    pub fn open(endpoint: Endpoint) -> Self {
        Self::open_with(endpoint, Endpoint::reread)
    }

    /// `open`, reading the endpoint again between attempts with `reread`.
    fn open_with(endpoint: Endpoint, reread: fn(&Endpoint, bool) -> Result<Endpoint>) -> Self {
        let (frames, outgoing) = mpsc::channel::<Out>();
        let (wake, woken) = std::os::unix::net::UnixStream::pair().expect("a socket pair for the connection's wake-ups");
        wake.set_nonblocking(true).expect("a non-blocking wake socket");
        woken.set_nonblocking(true).expect("a non-blocking wake socket");
        std::thread::spawn(move || supervise(endpoint, reread, &outgoing, &woken));
        Self { hub: Outbox { frames, wake: Some(std::sync::Arc::new(wake)), n: 0 }, next: std::sync::Arc::new(1.into()) }
    }

    /// Close the socket, telling every subscriber `why`, and dial again once the server list
    /// holds this server; the subscribers stay joined throughout.
    pub fn close(&self, why: String) {
        let _ = self.hub.put(Out::Close(why));
    }

    /// A new subscriber: its outbox and what the connection tells it. One that joins a link
    /// already up hears `Up` and then a `status` of its own.
    pub fn subscribe(&self) -> (Outbox, Events) {
        self.subscribe_as(false)
    }

    /// The server directory's subscription ([`crate::route::Router::join_directory`]).
    pub fn subscribe_directory(&self) -> (Outbox, Events) {
        self.subscribe_as(true)
    }

    fn subscribe_as(&self, directory: bool) -> (Outbox, Events) {
        let n = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (events, incoming) = fmpsc::unbounded();
        let _ = self.hub.put(Out::Join(n, events, directory));
        (Outbox { n, ..self.hub.clone() }, incoming)
    }
}

/// What the connection thread keeps across sockets: who listens, and the outage it last told them.
struct Hub {
    router: crate::route::Router,
    /// The endpoint of the link that is up now.
    up: Option<Endpoint>,
    announced: Option<String>,
    /// The last outage, told again to a subscriber that joins during it.
    outage: Option<Event>,
    /// `Failed` was told for the outage under way.
    failed: bool,
    /// Requests sent on this socket and not answered yet, by the `req` they went out with: the op,
    /// the pane it named and when it left. Their answers become `request` lines in the app log.
    asked: std::collections::HashMap<u64, (String, Option<String>, std::time::Instant)>,
    /// The key this connection's lines carry: the wheeld's id, or `local`.
    server: String,
    /// Failed tries since the link was last up.
    tries: usize,
    /// The ops wheeld's last `status` named as traffic: a request of one is logged only when it
    /// fails. Empty until a `status` arrives, so a link that never came up logs every request.
    quiet: std::collections::HashSet<String>,
}
/// Whether a request that worked is worth a line: not when wheeld calls its op traffic. A failure
/// is always logged and never asks.
fn worth_a_line(quiet: &std::collections::HashSet<String>, op: &str) -> bool {
    !quiet.contains(op)
}
impl Hub {
    /// Whether a connection line is worth shipping: the first few tries, then one in thirty, so a
    /// wheeld that stays down for days leaves a trail and not a flood.
    fn chatty(&self) -> bool {
        self.tries < 5 || self.tries % 30 == 0
    }
    /// A frame about to go out: remember it when an answer is due, else log it unless it is traffic.
    fn asked(&mut self, text: &str) {
        let Some((op, pane, req)) = crate::applog::frame_summary(text) else { return };
        match req {
            Some(req) => {
                self.asked.insert(req, (op, pane, std::time::Instant::now()));
            }
            None if worth_a_line(&self.quiet, &op) => crate::applog::info(crate::applog::area::NET, &crate::applog::request_line(&self.server, &op, pane.as_deref(), "sent", 0)),
            None => {}
        }
    }
    /// A frame from wheeld: when it answers a request, log how that ended.
    fn answered(&mut self, message: &ServerMsg) {
        let Some(req) = message.req() else { return };
        let Some((op, pane, since)) = self.asked.remove(&req) else { return };
        let (outcome, level) = match message {
            ServerMsg::Error { message, .. } => (format!("ok=false err={}", message.chars().take(160).collect::<String>().replace(' ', "_")), crate::applog::Level::Warning),
            // Traffic that worked leaves no line: a failure of any op always does.
            _ if !worth_a_line(&self.quiet, &op) => return,
            _ => ("ok=true".to_owned(), crate::applog::Level::Info),
        };
        crate::applog::log(level, crate::applog::area::NET, &crate::applog::request_line(&self.server, &op, pane.as_deref(), &outcome, since.elapsed().as_millis()));
    }
    /// The socket ended: the requests it never answered are logged as lost.
    fn lost_requests(&mut self) {
        for (_, (op, pane, since)) in self.asked.drain() {
            crate::applog::warn(crate::applog::area::NET, &crate::applog::request_line(&self.server, &op, pane.as_deref(), "ok=false err=the_link_ended_before_wheeld_answered", since.elapsed().as_millis()));
        }
    }
    /// A subscriber whose events are gone leaves through the router, so wheeld lets go of what
    /// only it held ([`crate::route::Router::gone`]).
    fn tell(&mut self, n: u32, event: Event) {
        if let Some(events) = self.router.subscribers.get(&n)
            && events.unbounded_send(event).is_err()
        {
            self.router.gone(n);
        }
    }
    fn broadcast(&mut self, event: impl Fn() -> Event) {
        let gone: Vec<u32> = self.router.subscribers.iter().filter(|(_, events)| events.unbounded_send(event()).is_err()).map(|(n, _)| *n).collect();
        for n in gone {
            self.router.gone(n);
        }
    }
    /// Why the outage under way began, in words.
    fn why(&self) -> String {
        match &self.outage {
            Some(Event::Down(why)) => why.clone(),
            _ => String::new(),
        }
    }
    fn outage_again(&self) -> Option<Event> {
        match &self.outage {
            Some(Event::Down(why)) => Some(Event::Down(why.clone())),
            Some(Event::Incompatible { server, client }) => Some(Event::Incompatible { server: *server, client: *client }),
            _ => None,
        }
    }
}

/// What a socket's thread does with one thing a subscriber queued. `Err` when every outbox is gone.
fn take(hub: &mut Hub, out: Out, live: Option<(&mut Socket, &wheel_proto::Offer, &mut bool)>) -> Result<(), Ended> {
    match out {
        Out::Join(n, events, directory) => {
            if directory {
                hub.router.join_directory(n, events);
            } else {
                hub.router.join(n, events);
            }
            match (&hub.up, live) {
                (Some(endpoint), Some((ws, _, unsent))) => {
                    let endpoint = endpoint.clone();
                    hub.tell(n, Event::Up(Box::new(endpoint)));
                    write(ws, unsent, json_status(crate::route::join(n, 1)))?;
                }
                _ => {
                    if let Some(event) = hub.outage_again() {
                        hub.tell(n, event);
                    }
                    if hub.failed {
                        let why = hub.why();
                        hub.tell(n, Event::Failed(why));
                    }
                }
            }
        }
        Out::Retry => hub.failed = false,
        Out::Close(why) => return Err(Ended::Lost { was_up: true, reason: Event::Down(why) }),
        Out::Leave(n) => {
            let undo = hub.router.leave(n);
            tell_owed(hub);
            if let Some((ws, _, unsent)) = live {
                for text in undo {
                    write(ws, unsent, text)?;
                }
            }
        }
        Out::Feed { id, query, body, done } => {
            hub.router.pictured(id);
            let up = hub.up.clone();
            std::thread::spawn(move || {
                let target = format!("/feed-picture/{id}?{query}");
                let sent = up.map(|endpoint| endpoint.put(wheel_proto::fetch::Put { target, if_match: None, body }));
                match &sent {
                    Some(Ok(reply)) if reply.status != 204 && reply.status != 410 => eprintln!("wheel-gpui: feed {id}: wheeld refused a picture ({}): {}", reply.status, reply.error()),
                    Some(Err(why)) => eprintln!("wheel-gpui: feed {id}: a picture did not reach wheeld: {why}"),
                    _ => {}
                }
                let _ = done.send(matches!(sent, Some(Ok(reply)) if reply.status == 204));
            });
        }
        Out::Put { n, id, film, body, back } => {
            hub.router.answered(id);
            let up = hub.up.clone();
            std::thread::spawn(move || {
                let target = wheel_proto::render_target(id, film);
                let bytes = body.len();
                let delivered = match up {
                    None => Err("the link to wheeld is down".to_owned()),
                    Some(endpoint) => match endpoint.put(wheel_proto::fetch::Put { target, if_match: None, body }) {
                        Ok(reply) if reply.status == 204 => Ok(()),
                        Ok(reply) => Err(format!("wheeld refused the picture ({}): {}", reply.status, reply.error())),
                        Err(why) => Err(format!("the picture did not reach wheeld: {why}")),
                    },
                };
                if let Err(message) = delivered {
                    eprintln!("wheel-gpui: render {id} of subscriber {n}, {bytes} bytes: {message}");
                    let _ = back.send(frame(&ClientMsg::RenderRefused { id, message }));
                }
            });
        }
        Out::Frame(n, text) => {
            let Some((ws, offer, unsent)) = live else { return Ok(()) };
            if let Err(refused) = offer.admit(&text) {
                refuse(hub, n, &text, refused);
                return Ok(());
            }
            match hub.router.outgoing(n, &text) {
                crate::route::Outgoing::Send(text) => {
                    hub.asked(&text);
                    write(ws, unsent, text)?
                }
                crate::route::Outgoing::Hold => {}
                crate::route::Outgoing::Answer(message) => hub.tell(n, Event::Message(message)),
            }
            tell_owed(hub);
        }
    }
    Ok(())
}

/// Hand each subscriber the events the router owes it.
fn tell_owed(hub: &mut Hub) {
    for (n, event) in hub.router.take_tells() {
        hub.tell(n, event);
    }
}

fn json_status(req: u64) -> String {
    frame(&ClientMsg::Status { req: Some(req) })
}

fn write(ws: &mut Socket, unsent: &mut bool, text: String) -> Result<(), Ended> {
    match ws.send(Message::text(text)) {
        Ok(()) => Ok(()),
        Err(e) if would_block(&e) => {
            *unsent = true;
            Ok(())
        }
        Err(_) => Err(Ended::Lost { was_up: true, reason: Event::Down("wheeld closed the socket".into()) }),
    }
}

/// Send what the router owes wheeld: answers it gave itself, and what a dropped subscriber held.
fn owed(hub: &mut Hub, ws: &mut Socket, unsent: &mut bool) -> Result<(), Ended> {
    for text in hub.router.take_back() {
        write(ws, unsent, text)?;
    }
    Ok(())
}

fn would_block(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(e) if e.kind() == std::io::ErrorKind::WouldBlock)
}

fn supervise(first: Endpoint, reread: fn(&Endpoint, bool) -> Result<Endpoint>, outgoing: &mpsc::Receiver<Out>, woken: &std::os::unix::net::UnixStream) {
    let mut hub = Hub { router: crate::route::Router::default(), up: None, announced: None, outage: None, failed: false, asked: Default::default(), server: first.server().to_owned(), tries: 0, quiet: Default::default() };
    let (mut endpoint, mut failures) = (first, 0usize);
    // A remote wheeld that is unpaired or turned off is not dialled again with its old credential.
    let mut paused = false;
    // A credential a paired wheeld refused: only another one, or a Retry, is dialled.
    let mut refused: Option<String> = None;
    loop {
        // A remote whose attempt never came up tries its next address on the next round.
        let advance;
        hub.tries = failures;
        let spent = refused.as_deref() == Some(endpoint.token.as_str());
        match if paused || spent { None } else { Some(session(&endpoint, outgoing, woken, &mut hub)) } {
            // Its other addresses are still tried.
            None => advance = spent,
            Some(Ended::ClientGone) => return,
            Some(Ended::Lost { was_up, reason }) => {
                hub.lost_requests();
                let (area, how) = (crate::applog::area::NET, if was_up { "closed" } else { "not opened" });
                let why = match &reason {
                    Event::Down(why) => why.clone(),
                    Event::Incompatible { server, client } => format!("compat level {server} on wheeld, {client} in this app"),
                    _ => String::new(),
                };
                let unpaired = why == PAIR_AGAIN;
                if unpaired {
                    refused = Some(endpoint.token.clone());
                }
                if hub.chatty() {
                    crate::applog::warn(area, &format!("link server={} {how} after {failures} failed tries: {why}", hub.server));
                }
                advance = !was_up;
                // An answer at another level is not a failed try.
                let failed = !was_up && matches!(reason, Event::Down(_));
                hub.up = None;
                if was_up {
                    failures = 0;
                    hub.announced = None;
                }
                // One event per kind of outage: a changed cause (not reachable, then too old, then
                // not reachable again) is announced, a repeat of it is not.
                let key = match &reason {
                    Event::Incompatible { server, .. } => format!("old {server}"),
                    _ if unpaired => "unpaired".to_owned(),
                    _ => "down".to_owned(),
                };
                hub.outage = Some(reason);
                if hub.announced.as_deref() != Some(key.as_str()) {
                    hub.announced = Some(key);
                    if let Some(outage) = hub.outage_again() {
                        hub.broadcast(|| clone_outage(&outage));
                    }
                }
                if !failed {
                    hub.failed = false;
                } else if !hub.failed {
                    hub.failed = true;
                    hub.broadcast(|| Event::Failed(why.clone()));
                }
            }
        }
        // Joins and leaves that came while the socket was down still count.
        let pause = BACKOFF[failures.min(BACKOFF.len() - 1)];
        hub.tries = failures + 1;
        if hub.chatty() && refused.is_none() {
            crate::applog::info(crate::applog::area::NET, &format!("reconnect server={} try={} wait_ms={}", hub.server, failures + 1, pause.as_millis()));
        }
        let until = std::time::Instant::now() + pause;
        failures += 1;
        loop {
            match outgoing.recv_timeout(until.saturating_duration_since(std::time::Instant::now())) {
                Ok(out) => {
                    let now = matches!(out, Out::Retry);
                    let _ = take(&mut hub, out, None);
                    if now {
                        refused = None;
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
        paused = false;
        match reread(&endpoint, advance) {
            Ok(fresh) => endpoint = fresh,
            Err(error) => {
                paused = endpoint.remote.is_some();
                crate::applog::error(crate::applog::area::NET, &format!("reconnect server={} cannot read its endpoint{}: {error:#}", hub.server, if paused { " (paused, not dialled again until paired)" } else { "" }));
                if hub.announced.as_deref() != Some("down") {
                    hub.announced = Some("down".to_owned());
                    let why = format!("{error:#}");
                    hub.outage = Some(Event::Down(why.clone()));
                    hub.broadcast(|| Event::Down(why.clone()));
                }
                if !hub.failed {
                    hub.failed = true;
                    let why = format!("{error:#}");
                    hub.broadcast(|| Event::Failed(why.clone()));
                }
            }
        }
    }
}

fn clone_outage(event: &Event) -> Event {
    match event {
        Event::Down(why) => Event::Down(why.clone()),
        Event::Incompatible { server, client } => Event::Incompatible { server: *server, client: *client },
        _ => Event::Down(String::new()),
    }
}

enum Ended {
    ClientGone,
    Lost { was_up: bool, reason: Event },
}

/// One socket from open to close. Every frame a subscriber queues passes the offer of the wheeld
/// at the other end (`Offer::admit`): one whose op it did not list is answered here with an
/// `error` and never sent.
fn session(endpoint: &Endpoint, outgoing: &mpsc::Receiver<Out>, woken: &std::os::unix::net::UnixStream, hub: &mut Hub) -> Ended {
    let lost = |was_up, why: String| Ended::Lost { was_up, reason: Event::Down(why) };
    // An ssh:// host is dialled through a tunnel that lives exactly as long as this session.
    let (_tunnel, tunnelled);
    let endpoint = match endpoint.remote.as_ref().map(|r| r.route) {
        Some(wheel_proto::hosts::Route::Ssh) => match crate::ssh::open(endpoint) {
            Ok((tunnel, through)) => {
                (_tunnel, tunnelled) = (Some(tunnel), through);
                &tunnelled
            }
            Err(error) => return lost(false, format!("{error:#}")),
        },
        _ => endpoint,
    };
    let pin = endpoint.remote.as_ref().map(|r| r.fingerprint.as_str()).filter(|f| !f.is_empty());
    let route = endpoint.remote.as_ref().map_or("local".to_owned(), |r| format!("{:?}", r.route));
    if hub.chatty() {
        crate::applog::info(crate::applog::area::NET, &format!("dial server={} route={route} pinned={}", hub.server, pin.is_some()));
    }
    let mut ws = match socket(&endpoint.ws, pin) {
        Ok(ws) => ws,
        Err(error) => return lost(false, unopened(&error, endpoint, crate::servers::enroll_tailnet)),
    };
    if let Some(Err(error)) = tcp(&ws).map(|s| s.set_nonblocking(true)) {
        return lost(false, format!("{error}"));
    }
    hub.router.reset();
    // A frame the socket could not take at once waits in tungstenite's buffer until it can.
    let mut unsent = false;
    if let Err(ended) = write(&mut ws, &mut unsent, json_status(1)) {
        return ended;
    }
    let mut offer: Option<wheel_proto::Offer> = None;
    let Some(socket_fd) = tcp(&ws).map(std::os::fd::AsRawFd::as_raw_fd) else { return lost(false, "wheeld is not a socket".into()) };
    let status_due = std::time::Instant::now() + STATUS_TIMEOUT;
    loop {
        // Until the first status arrives, poll waits only as long as is left of STATUS_TIMEOUT.
        let wait = match offer {
            Some(_) => -1,
            None => match status_due.checked_duration_since(std::time::Instant::now()).filter(|left| !left.is_zero()) {
                Some(left) => i32::try_from(left.as_millis()).unwrap_or(i32::MAX).max(1),
                None => {
                    let why = format!("wheeld at {} took the connection but sent no status within {} s", endpoint.url, STATUS_TIMEOUT.as_secs());
                    eprintln!("wheel: {why}; dialling again");
                    return lost(false, why);
                }
            },
        };
        // Sleep until wheeld sends, a subscriber queues a frame, or a held frame can go out.
        let mut fds = [
            libc::pollfd { fd: socket_fd, events: libc::POLLIN | if unsent { libc::POLLOUT } else { 0 }, revents: 0 },
            libc::pollfd { fd: std::os::fd::AsRawFd::as_raw_fd(woken), events: libc::POLLIN, revents: 0 },
        ];
        // SAFETY: two pollfds owned by this frame, for descriptors this session keeps open.
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, wait) } < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return lost(offer.is_some(), format!("waiting on wheeld's socket: {}", std::io::Error::last_os_error()));
        }
        let mut drain = [0u8; 64];
        while matches!(std::io::Read::read(&mut &*woken, &mut drain), Ok(n) if n > 0) {}
        if unsent {
            match ws.flush() {
                Ok(()) => unsent = false,
                Err(e) if would_block(&e) => {}
                Err(_) => return lost(offer.is_some(), "wheeld closed the socket".into()),
            }
        }
        loop {
            match outgoing.try_recv() {
                Ok(out) => {
                    // Before the link is up a frame is dropped; a join or leave still counts.
                    let live = offer.as_ref().map(|offer| (&mut ws, offer, &mut unsent));
                    if let Err(ended) = take(hub, out, live) {
                        return ended;
                    }
                    if offer.is_some()
                        && let Err(ended) = owed(hub, &mut ws, &mut unsent)
                    {
                        return ended;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return Ended::ClientGone,
            }
        }
        // Every frame that has arrived, those tungstenite already holds included: poll would not
        // wake for a frame read into its buffer along with the one before it.
        loop {
            match ws.read() {
                Ok(Message::Text(t)) => {
                    // A frame this build's proto crate cannot read (an event a newer server added) is
                    // dropped: nothing in the client reads it.
                    let message = serde_json::from_str::<ServerMsg>(&t).ok();
                    // Every `status` names what wheeld offers; the first decides whether the link comes
                    // up. A status from another level may not read as this build's `ServerMsg`, so
                    // before the link is up its offer is read on its own.
                    let fresh = match &message {
                        Some(message) => message.offer(),
                        None if offer.is_none() => wheel_proto::Offer::read(&t),
                        None => None,
                    };
                    if let Some(fresh) = fresh {
                        if let Err(mismatch) = fresh.check() {
                            crate::applog::error(crate::applog::area::NET, &format!("handshake server={} refused: wheeld is at compat level {}, this app at {}", hub.server, mismatch.server, mismatch.client));
                            return Ended::Lost { was_up: offer.is_some(), reason: Event::Incompatible { server: mismatch.server, client: mismatch.client } };
                        }
                        let first = offer.is_none();
                        hub.quiet = fresh.quiet_ops.iter().cloned().collect();
                        offer = Some(fresh);
                        if first {
                            if let Some(remote) = &endpoint.remote
                                && let Err(error) = crate::servers::answered(&crate::servers::default_file(), &remote.id, &endpoint.url)
                            {
                                eprintln!("wheel: keeping which address answered for {}: {error:#}", remote.id);
                            }
                            crate::applog::info(crate::applog::area::NET, &format!("handshake server={} up: compat={} protocol={} ops={}", hub.server, offer.as_ref().map_or(0, |o| o.compat), offer.as_ref().map_or(0, |o| o.protocol), offer.as_ref().map_or(0, |o| o.ops.len())));
                            hub.up = Some(endpoint.clone());
                            hub.outage = None;
                            hub.announced = None;
                            hub.failed = false;
                            hub.broadcast(|| Event::Up(Box::new(endpoint.clone())));
                        }
                    } else if offer.is_none() {
                        continue;
                    }
                    let Some(message) = message else { continue };
                    hub.answered(&message);
                    for (n, message) in hub.router.incoming(message, &t) {
                        hub.tell(n, Event::Message(Box::new(message)));
                    }
                    tell_owed(hub);
                    if let Err(ended) = owed(hub, &mut ws, &mut unsent) {
                        return ended;
                    }
                }
                Ok(Message::Close(_)) => return lost(offer.is_some(), "wheeld closed the socket".into()),
                Ok(_) => {}
                Err(e) if would_block(&e) => break,
                Err(error) => return lost(offer.is_some(), format!("{error}")),
            }
        }
    }
}

/// Tell subscriber `n` its frame was refused, and answer its request with the `error` wheeld would send.
fn refuse(hub: &mut Hub, n: u32, text: &str, refused: wheel_proto::Refused) {
    #[derive(Deserialize)]
    struct Req {
        req: Option<u64>,
    }
    let req = serde_json::from_str::<Req>(text).ok().and_then(|r| r.req);
    let message = refused.to_string();
    hub.tell(n, Event::Refused { op: refused.op });
    hub.tell(n, Event::Message(Box::new(ServerMsg::Error { req, term: None, message })));
}

#[cfg(test)]
pub(crate) mod tests {
    #[test]
    fn a_credential_goes_only_to_a_pinned_host_a_tailnet_node_or_this_machine() {
        let pin = "ab".repeat(32);
        let dial = |ws: &str, pin: Option<&str>| super::tls(ws, pin).map(|config| config.is_some()).map_err(|e| e.to_string());
        assert_eq!(dial("wss://box.lan:7430/ws?token=t", Some(&pin)), Ok(true));
        assert_eq!(dial("wss://node.tail1234.ts.net/ws?token=t", None), Ok(true));
        assert_eq!(dial("ws://127.0.0.1:7420/ws?token=t", None), Ok(false));
        assert_eq!(dial("ws://[::1]:50123/ws?token=t", None), Ok(false));
        // A saved address with no pin, or one that is not TLS, never gets the credential.
        let refused = dial("wss://box.lan:7430/ws?token=t", None).unwrap_err();
        assert!(refused.contains("box.lan") && refused.contains("pair with it again") && !refused.contains("token"), "{refused}");
        for (ws, pin) in [("ws://box.lan:7430/ws", None), ("ws://box.lan:7430/ws", Some(pin.as_str())), ("ws://127.0.0.1:7430/ws", Some(pin.as_str()))] {
            assert!(dial(ws, pin).unwrap_err().contains("pair with it again"), "{ws}");
        }
    }

    #[test]
    fn a_request_that_worked_is_logged_unless_its_op_is_traffic() {
        let quiet: std::collections::HashSet<String> = ["file_watch".to_owned()].into();
        assert!(!super::worth_a_line(&quiet, "file_watch"), "a watch that worked is traffic");
        assert!(super::worth_a_line(&quiet, "agent_send"), "an action is logged");
        assert!(super::worth_a_line(&Default::default(), "file_watch"), "with no list every request is logged");
    }
    #[test]
    fn a_tailnet_node_refusing_the_credential_enrolls_again_and_nothing_else_does() {
        // A server that answers every upgrade with 401, as a node does to a refused device.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(1) {
                use std::io::{Read as _, Write as _};
                let mut stream = stream.unwrap();
                let mut head = [0u8; 2048];
                let _ = stream.read(&mut head);
                let _ = stream.write_all(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
            }
        });
        let error = socket(&format!("ws://127.0.0.1:{port}/ws?token=old"), None).err().expect("a 401 opens no socket");
        assert_eq!(error.downcast_ref::<Refused>().map(|r| r.status), Some(401));

        let node = Endpoint::tailnet("https://wheel-dev.example.ts.net", "dev-id", "old").unwrap();
        let mut asked = vec![];
        let why = unopened(&error, &node, |id, url| {
            asked.push((id.to_owned(), url.to_owned()));
            Ok(())
        });
        assert_eq!(asked, [("dev-id".to_owned(), "https://wheel-dev.example.ts.net".to_owned())]);
        assert!(why.ends_with("; enrolled again"), "{why}");
        let why = unopened(&error, &node, |_, _| Err(anyhow::anyhow!("no tailnet")));
        assert!(why.ends_with("; enrolling again failed: no tailnet"), "{why}");

        // A pinned https address keeps its credential: a 401 there is reported, never repaired.
        let https = Endpoint::remote("wss://dev:7430/ws", "dev-id", "old", "ab");
        let why = unopened(&error, &https, |_, _| panic!("only a tailnet node enrolls again"));
        assert_eq!(why, PAIR_AGAIN);
        // Nor does a tailnet node that failed some other way.
        let other = anyhow::anyhow!("connection refused");
        assert_eq!(unopened(&other, &node, |_, _| panic!("only a 401 enrolls again")), "connection refused");
    }

    use super::*;
    use wheel_proto::COMPAT;
    use serde_json::json;
    use std::{net::TcpListener, sync::{Arc, Mutex}};

    /// A `status` reply at compatibility level `compat`, listing every op, with one space, as
    /// wheeld writes it.
    pub(crate) fn status_frame(compat: u32) -> String {
        json!({"ev":"status","req":1,"version":"test","protocol":wheel_proto::PROTOCOL_VERSION,"compat":compat,"ops":wheel_proto::ops(),"uptime_secs":0,"log_path":"/dev/null","terms":[],"perms":[],
            "spaces":[{"id":"s1","name":"wheel","root":{"node":"pane","id":"p1","kind":"empty"}}],
            "sessions":[{"id":"n1","name":"Main","spaces":["s1"]}]}).to_string()
    }
    #[test]
    fn an_image_sized_frame_from_wheeld_is_read() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut ws = tungstenite::accept(listener.accept().unwrap().0).unwrap();
            ws.send(tungstenite::Message::text("x".repeat(17 << 20))).unwrap();
            let _ = ws.read();
        });
        let mut ws = socket(&url, None).unwrap();
        assert_eq!(ws.read().expect("a 17 MiB frame").len(), 17 << 20);
        drop(ws);
        server.join().unwrap();
    }
    #[test]
    fn a_window_gets_up_and_its_status_in_one_batch() {
        let msg = |text: &str| Event::Message(Box::new(serde_json::from_str(text).unwrap()));
        let (at, file) = endpoint(1, "t");
        let endpoint = || Event::Up(Box::new(at.clone()));
        let mut batch = UpBatch::default();
        assert_eq!(batch.take(msg(&marker_frame(1))).len(), 1, "before any Up, each event goes at once");
        assert!(batch.take(endpoint()).is_empty());
        assert!(batch.take(msg(&marker_frame(2))).is_empty(), "held after Up");
        assert_eq!(batch.take(msg(&status_frame(COMPAT))).len(), 3, "the status releases Up, the broadcast and itself");
        assert_eq!(batch.take(msg(&marker_frame(3))).len(), 1);
        assert!(batch.take(endpoint()).is_empty());
        assert_eq!(batch.take(Event::Down("gone".into())).len(), 2, "a link that drops before its status releases what was held");
        let _ = std::fs::remove_file(file);
    }
    /// A `spaces` broadcast whose session is named `marker`, so a test can tell which
    /// connection's frames it reads.
    fn marker_frame(marker: u32) -> String {
        json!({"ev":"spaces","spaces":[],"sessions":[{"id":"n1","name":marker.to_string(),"spaces":[]}]}).to_string()
    }

    /// A stand-in wheeld: for each scripted connection, record the token in the URL, answer the
    /// first frame with a `status` at level `compat`, then either close (`hold` false) or keep reading.
    fn serve(script: Vec<(u32, bool)>) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let tokens = Arc::new(Mutex::new(vec![]));
        let seen = tokens.clone();
        std::thread::spawn(move || {
            for (compat, hold) in script {
                let (stream, _) = listener.accept().unwrap();
                let seen = seen.clone();
                let mut ws = tungstenite::accept_hdr(stream, move |request: &tungstenite::handshake::server::Request, response| {
                    seen.lock().unwrap().push(request.uri().query().unwrap_or_default().to_owned());
                    Ok(response)
                })
                .unwrap();
                ws.read().unwrap();
                ws.send(Message::text(status_frame(compat))).unwrap();
                ws.send(Message::text(marker_frame(compat))).unwrap();
                if hold {
                    while ws.read().is_ok() {}
                }
            }
        });
        (port, tokens)
    }
    #[test]
    fn an_inspect_from_wheeld_reaches_a_window_as_an_event() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (at, file) = endpoint(listener.local_addr().unwrap().port(), "t");
        std::thread::spawn(move || {
            let mut ws = tungstenite::accept(listener.accept().unwrap().0).unwrap();
            ws.read().unwrap();
            ws.send(Message::text(status_frame(COMPAT))).unwrap();
            while let Ok(frame) = ws.read() {
                if frame.to_text().is_ok_and(|t| t.contains("render_offer")) {
                    ws.send(Message::text(json!({"ev":"inspect_pane","id":7,"pane":"p1","action":"observe"}).to_string())).unwrap();
                }
            }
        });
        let (_connection, out, mut events) = open(at);
        while !matches!(next(&mut events), Event::Up(_)) {}
        out.send(crate::daemon::frame(&ClientMsg::RenderOffer { kind: wheel_proto::ClientKind::Mac })).unwrap();
        loop {
            if let Event::Inspect { id, pane, action, .. } = next(&mut events) {
                assert_eq!((id, pane.as_str(), action.as_str()), (7, "p1", "observe"));
                break;
            }
        }
        let _ = std::fs::remove_file(file);
    }
    fn open(endpoint: Endpoint) -> (Connection, Outbox, fmpsc::UnboundedReceiver<Event>) {
        let connection = Connection::open(endpoint);
        let (out, events) = connection.subscribe();
        (connection, out, events)
    }
    fn next(events: &mut fmpsc::UnboundedReceiver<Event>) -> Event {
        let end = std::time::Instant::now() + Duration::from_secs(15);
        while std::time::Instant::now() < end {
            if let Ok(event) = events.try_recv() {
                return event;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("no event in 15 s");
    }
    fn endpoint(port: u16, token: &str) -> (Endpoint, PathBuf) {
        let file = std::env::temp_dir().join(format!("wheel-gpui-token-{port}"));
        std::fs::write(&file, token).unwrap();
        (Endpoint::new(&format!("ws://127.0.0.1:{port}/ws"), &file).unwrap(), file)
    }

    #[test]
    fn the_socket_sends_small_frames_at_once() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            while ws.read().is_ok() {}
        });
        let ws = socket(&format!("ws://127.0.0.1:{port}/ws"), None).unwrap();
        let MaybeTlsStream::Plain(stream) = ws.get_ref() else { panic!("not a plain socket") };
        assert!(stream.nodelay().unwrap(), "Nagle is on");
    }

    #[test]
    fn an_idle_link_sends_a_queued_frame_at_once_and_still_hears_a_late_one() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (heard, heard_rx) = mpsc::channel::<(String, std::time::Instant)>();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            ws.read().unwrap();
            ws.send(Message::text(status_frame(COMPAT))).unwrap();
            // Quiet, then a frame wheeld sends unasked.
            std::thread::sleep(Duration::from_millis(400));
            ws.send(Message::text(marker_frame(7))).unwrap();
            while let Ok(Message::Text(t)) = ws.read() {
                let _ = heard.send((t.to_string(), std::time::Instant::now()));
            }
        });
        let (endpoint, _) = endpoint(port, "t");
        let (_held, out, mut connection) = open(endpoint);
        assert!(matches!(next(&mut connection), Event::Up(_)));
        assert!(matches!(next(&mut connection), Event::Message(m) if matches!(*m, ServerMsg::Status { .. })));
        assert!(matches!(next(&mut connection), Event::Message(m) if matches!(&*m, ServerMsg::Spaces { sessions, .. } if sessions[0].name == "7")), "the late frame never arrived");

        // Idle now: a queued frame goes out when it is queued, not at the next timer.
        std::thread::sleep(Duration::from_millis(200));
        let sent = std::time::Instant::now();
        out.send(frame(&ClientMsg::Status { req: Some(9) })).unwrap();
        let (text, at) = heard_rx.recv_timeout(Duration::from_secs(5)).expect("the frame never reached wheeld");
        assert!(text.contains(&format!("\"req\":{}", crate::route::join(1, 9))), "the first subscriber's req goes out rewritten: {text}");
        // Inside the 30 ms read timeout this replaced, with room for a loaded machine.
        assert!(at.duration_since(sent) < Duration::from_millis(25), "the frame waited {:?}", at.duration_since(sent));
    }

    #[test]
    fn a_subscriber_dropped_without_leaving_detaches_its_agent_on_wheeld() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (heard, heard_rx) = mpsc::channel::<String>();
        let (poke, poked) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            ws.read().unwrap();
            ws.send(Message::text(status_frame(COMPAT))).unwrap();
            let Ok(Message::Text(t)) = ws.read() else { return };
            let _ = heard.send(t.to_string());
            // The subscriber is gone now: a broadcast is what finds it gone.
            poked.recv().unwrap();
            ws.send(Message::text(marker_frame(7))).unwrap();
            while let Ok(Message::Text(t)) = ws.read() {
                let _ = heard.send(t.to_string());
            }
        });
        let (endpoint, _) = endpoint(port, "t");
        let (_held, out, mut events) = open(endpoint);
        assert!(matches!(next(&mut events), Event::Up(_)));
        out.send(r#"{"op":"agent_attach","agent":"a"}"#.to_owned()).unwrap();
        assert!(heard_rx.recv_timeout(Duration::from_secs(5)).unwrap().contains("agent_attach"));
        drop(events);
        poke.send(()).unwrap();
        let detach: serde_json::Value = serde_json::from_str(&heard_rx.recv_timeout(Duration::from_secs(5)).expect("no agent_detach reached wheeld")).unwrap();
        assert_eq!(detach, json!({"op":"agent_detach","agent":"a"}));
    }

    #[test]
    fn reconnects_after_the_socket_closes_and_rereads_the_token() {
        let (port, tokens) = serve(vec![(COMPAT, false), (COMPAT, true)]);
        let (endpoint, file) = endpoint(port, "one");
        let (_held, _out, mut connection) = open(endpoint);
        assert!(matches!(next(&mut connection), Event::Up(e) if e.token == "one"));
        assert!(matches!(next(&mut connection), Event::Message(m) if matches!(*m, ServerMsg::Status { compat, .. } if compat == COMPAT)));
        assert!(matches!(next(&mut connection), Event::Message(m) if matches!(&*m, ServerMsg::Spaces { sessions, .. } if sessions[0].name == COMPAT.to_string())));
        assert!(matches!(next(&mut connection), Event::Down(_)));
        std::fs::write(&file, "two").unwrap();
        assert!(matches!(next(&mut connection), Event::Up(e) if e.token == "two"));
        assert_eq!(*tokens.lock().unwrap(), ["token=one", "token=two"]);
    }

    #[test]
    fn a_closed_connection_tells_its_subscriber_and_brings_it_back_up() {
        let (port, tokens) = serve(vec![(COMPAT, true), (COMPAT, true)]);
        let (endpoint, _) = endpoint(port, "t");
        let (held, _out, mut events) = open(endpoint);
        assert!(matches!(next(&mut events), Event::Up(_)));
        held.close("removed".into());
        while !matches!(next(&mut events), Event::Down(why) if why == "removed") {}
        while !matches!(next(&mut events), Event::Up(_)) {}
        assert_eq!(tokens.lock().unwrap().len(), 2, "the same subscriber hears the second socket");
    }

    #[test]
    fn a_frame_with_an_event_kind_or_phase_this_build_does_not_know_still_arrives() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            ws.read().unwrap();
            // A status whose agent pane is in a phase a newer wheeld added.
            let status = json!({"ev":"status","req":1,"version":"test","protocol":wheel_proto::PROTOCOL_VERSION,"compat":COMPAT,"ops":wheel_proto::ops(),"uptime_secs":0,"log_path":"/dev/null","terms":[],"perms":[],
                "spaces":[{"id":"s1","name":"wheel","cwd":"/w","root":{"node":"pane","id":"p1","kind":"agent","agent":"a1","harness":"claude","state":{"phase":"dreaming"}}}],
                "sessions":[{"id":"n1","name":"Main","spaces":["s1"]}]});
            ws.send(Message::text(status.to_string())).unwrap();
            // wheeld streams an agent to a connection that attached it.
            while !matches!(ws.read(), Ok(Message::Text(t)) if t.contains("agent_attach")) {}
            let attached = json!({"ev":"agent_attached","agent":"a1","now":0,"state":{"phase":"ready"},"events":[
                {"kind":"text","text":"before"},{"kind":"hologram","at":7,"frames":3},{"kind":"text","text":"after"}]});
            ws.send(Message::text(attached.to_string())).unwrap();
            while ws.read().is_ok() {}
        });
        let (endpoint, _) = endpoint(port, "t");
        let (_held, out, mut connection) = open(endpoint);
        assert!(matches!(next(&mut connection), Event::Up(_)));
        let Event::Message(status) = next(&mut connection) else { panic!("no status") };
        let ServerMsg::Status { spaces, .. } = *status else { panic!("not a status") };
        out.send(frame(&ClientMsg::AgentAttach { req: None, agent: "a1".into() })).unwrap();
        let wheel_proto::Node::Pane { kind: wheel_proto::PaneKind::Agent { state: Some(state), .. }, .. } = &spaces[0].root else { panic!("no agent pane: {:?}", spaces[0].root) };
        assert_eq!(state.phase(), "dreaming");
        let Event::Message(attached) = next(&mut connection) else { panic!("no agent_attached") };
        let ServerMsg::AgentAttached { events, .. } = *attached else { panic!("not agent_attached") };
        let kinds: Vec<_> = events.iter().map(|e| (e.at, serde_json::to_value(&e.event).unwrap()["kind"].clone())).collect();
        assert_eq!(kinds, [(None, json!("text")), (Some(7), json!("hologram")), (None, json!("text"))]);
        // Kept whole: written back exactly as it arrived.
        assert_eq!(serde_json::to_value(&events[1]).unwrap(), json!({"kind":"hologram","at":7,"frames":3}));
    }

    #[test]
    fn a_wheeld_that_never_answers_status_is_dialled_again() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            // The first wheeld takes the socket and the status request, then says nothing.
            let (stream, _) = listener.accept().unwrap();
            let mut silent = tungstenite::accept(stream).unwrap();
            silent.read().unwrap();
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            ws.read().unwrap();
            ws.send(Message::text(status_frame(COMPAT))).unwrap();
            while ws.read().is_ok() {}
            drop(silent);
        });
        let (endpoint, _) = endpoint(port, "t");
        let (_held, _out, mut connection) = open(endpoint);
        let started = std::time::Instant::now();
        assert!(matches!(next(&mut connection), Event::Down(why) if why.contains("sent no status within 5 s")));
        assert!(matches!(next(&mut connection), Event::Failed(_)), "a try that never opened");
        assert!(started.elapsed() >= STATUS_TIMEOUT, "gave up before the deadline");
        assert!(matches!(next(&mut connection), Event::Up(_)), "the second wheeld never came up");
    }

    #[test]
    fn an_older_compatibility_level_is_reported_once_and_a_restart_to_the_new_one_connects() {
        let (port, _) = serve(vec![(COMPAT - 1, false), (COMPAT - 1, false), (COMPAT, true)]);
        let (endpoint, _) = endpoint(port, "t");
        let (_held, _out, mut connection) = open(endpoint);
        assert!(matches!(next(&mut connection), Event::Incompatible { server, client } if server == COMPAT - 1 && client == COMPAT));
        // The second old answer announces nothing; the next event is the new server's Up.
        assert!(matches!(next(&mut connection), Event::Up(_)));
    }

    #[test]
    fn a_daemon_that_is_not_there_is_announced_once_and_connected_when_it_starts() {
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let (endpoint, _) = endpoint(port, "t");
        let (_held, _out, mut connection) = open(endpoint);
        assert!(matches!(next(&mut connection), Event::Down(_)));
        assert!(matches!(next(&mut connection), Event::Failed(_)), "a try that never opened");
        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            ws.read().unwrap();
            ws.send(Message::text(status_frame(COMPAT))).unwrap();
            while ws.read().is_ok() {}
        });
        assert!(matches!(next(&mut connection), Event::Up(_)));
    }

    #[test]
    fn a_refused_credential_is_dialled_again_only_on_retry() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let dials = Arc::new(Mutex::new(0));
        let counted = dials.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                use std::io::{Read as _, Write as _};
                let mut stream = stream.unwrap();
                *counted.lock().unwrap() += 1;
                let _ = stream.read(&mut [0u8; 2048]);
                let _ = stream.write_all(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
            }
        });
        let paired = Endpoint::remote(&format!("ws://127.0.0.1:{port}/ws"), "dev-id", "old", "");
        // The server list still holds the refused credential.
        let connection = Connection::open_with(paired, |endpoint, _| Ok(endpoint.clone()));
        let (out, mut events) = connection.subscribe();
        assert!(matches!(next(&mut events), Event::Down(why) if why == PAIR_AGAIN));
        assert!(matches!(next(&mut events), Event::Failed(why) if why == PAIR_AGAIN));
        // Long enough for the two retries the backoff would have made.
        std::thread::sleep(BACKOFF[0] + BACKOFF[1] + BACKOFF[0]);
        assert_eq!(*dials.lock().unwrap(), 1);
        out.retry();
        assert!(matches!(next(&mut events), Event::Failed(why) if why == PAIR_AGAIN));
        assert_eq!(*dials.lock().unwrap(), 2);
    }

    #[test]
    fn a_retry_dials_again_and_says_why_it_failed_again() {
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let (endpoint, _) = endpoint(port, "t");
        let (_held, out, mut connection) = open(endpoint);
        assert!(matches!(next(&mut connection), Event::Down(_)));
        assert!(matches!(next(&mut connection), Event::Failed(why) if !why.is_empty()));
        out.retry();
        assert!(matches!(next(&mut connection), Event::Failed(why) if !why.is_empty()), "the retry said nothing");
    }

    #[test]
    fn an_unreachable_daemon_that_starts_old_is_reported_as_old() {
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let (endpoint, _) = endpoint(port, "t");
        let (_held, _out, mut connection) = open(endpoint);
        assert!(matches!(next(&mut connection), Event::Down(_)));
        assert!(matches!(next(&mut connection), Event::Failed(_)), "a try that never opened");
        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
        std::thread::spawn(move || loop {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            ws.read().unwrap();
            // An old server's status, with none of the fields later builds added.
            ws.send(Message::text(json!({"ev":"status","protocol":1}).to_string())).unwrap();
        });
        assert!(matches!(next(&mut connection), Event::Incompatible { server: 0, .. }));
    }

    #[test]
    fn an_older_server_missing_an_op_connects_and_only_that_op_is_held_back() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let received = Arc::new(Mutex::new(vec![]));
        let seen = received.clone();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            ws.read().unwrap();
            let mut status: serde_json::Value = serde_json::from_str(&status_frame(COMPAT)).unwrap();
            status["protocol"] = json!(wheel_proto::PROTOCOL_VERSION - 1);
            status["ops"] = json!(wheel_proto::ops().iter().filter(|op| **op != "pane_reload").collect::<Vec<_>>());
            ws.send(Message::text(status.to_string())).unwrap();
            while let Ok(message) = ws.read() {
                if let Message::Text(text) = message {
                    seen.lock().unwrap().push(wheel_proto::op_of(&text).unwrap_or_default());
                }
            }
        });
        let (endpoint, _) = endpoint(port, "t");
        let (_held, out, mut connection) = open(endpoint);
        assert!(matches!(next(&mut connection), Event::Up(_)));
        assert!(matches!(next(&mut connection), Event::Message(m) if matches!(*m, ServerMsg::Status { .. })));
        let reload = ClientMsg::PaneReload { req: Some(7), pane: "p1".into(), set: Default::default(), unset: vec![] };
        out.send(frame(&reload)).unwrap();
        out.send(frame(&ClientMsg::Status { req: Some(8) })).unwrap();
        assert!(matches!(next(&mut connection), Event::Refused { op } if op == "pane_reload"));
        let Event::Message(error) = next(&mut connection) else { panic!("no error") };
        let ServerMsg::Error { req: Some(7), message, .. } = *error else { panic!("not the refusal: {error:?}") };
        assert!(message.contains("`pane_reload`"), "{message}");
        let end = std::time::Instant::now() + Duration::from_secs(15);
        while received.lock().unwrap().is_empty() && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(*received.lock().unwrap(), ["status"], "wheeld got the status and never the refused op");
    }
}
