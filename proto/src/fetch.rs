//! A client's file bytes over HTTP on its wheeld's address, with the same token and the same TLS
//! trust as that client's socket: `GET /file` reads a picture or video on wheeld's machine, and
//! `PUT /render/<id>` answers a render with the picture or movie the client made.

use std::time::Duration;

use http_body_util::BodyExt;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::hosts::{file_target, from_query_value, query_value, FILE_PATH_HEADER};

/// The stream under a request: plain TCP, TLS or an ssh forwarding's Unix socket.
pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// One file asked for. A relative `path` is read against `cwd`; with `pane`, `path` is relative to
/// that Files pane's folder (ADR-0068) and any file there is served.
#[derive(Clone, Debug, Default)]
pub struct Ask {
    pub path: String,
    pub cwd: Option<String>,
    pub pane: Option<String>,
    /// Any file at `path`, not only a picture or video: one a client opens in another app.
    pub any: bool,
    /// The `etag` of the copy already held: a file still at it is answered 304 with no body.
    pub unless: Option<String>,
    /// The first and last byte wanted; the whole file without it.
    pub range: Option<(u64, u64)>,
}

/// wheeld's answer.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    /// The file read, symlinks followed.
    pub path: Option<String>,
    pub mime: Option<String>,
    pub etag: Option<String>,
    /// The whole file's length, from a `Range` answer's `Content-Range`.
    pub total: Option<u64>,
    /// The file's bytes, or why there are none.
    pub body: Vec<u8>,
}

impl Reply {
    /// Why the file was not sent.
    pub fn error(&self) -> String {
        String::from_utf8_lossy(&self.body).trim().to_owned()
    }
}

/// The request target for `ask`: a Files pane's file, or a picture or video by path.
fn target(ask: &Ask) -> String {
    match &ask.pane {
        Some(pane) => pane_target(pane, &ask.path),
        None if ask.any => format!("{}&any=1", file_target(&ask.path, ask.cwd.as_deref())),
        None => file_target(&ask.path, ask.cwd.as_deref()),
    }
}

/// `/file?pane=…&path=…`.
pub fn pane_target(pane: &str, path: &str) -> String {
    format!("/file?pane={}&path={}", query_value(pane), query_value(path))
}

/// One `PUT`: `body` sent to `target` (a Files pane's file is [`pane_target`]), guarded by
/// `if_match`, the `etag` the writer read, when it names one.
#[derive(Clone, Debug, Default)]
pub struct Put {
    pub target: String,
    pub if_match: Option<String>,
    pub body: Vec<u8>,
}

/// A request's body, the whole of it in hand.
type Body = http_body_util::Full<hyper::body::Bytes>;

fn get_request(authority: &str, token: &str, ask: &Ask) -> Result<hyper::Request<Body>, String> {
    let mut request = hyper::Request::get(target(ask))
        .header("host", authority)
        .header("authorization", format!("Bearer {token}"));
    if let Some(tag) = &ask.unless {
        request = request.header("if-none-match", tag);
    }
    if let Some((first, last)) = ask.range {
        request = request.header("range", format!("bytes={first}-{last}"));
    }
    request.body(Body::default()).map_err(|e| e.to_string())
}

fn link_request(authority: &str, token: &str, ask: &Ask) -> Result<hyper::Request<Body>, String> {
    let target = target(ask).replacen("/file?", "/file/link?", 1);
    hyper::Request::post(target)
        .header("host", authority)
        .header("authorization", format!("Bearer {token}"))
        .header("content-length", 0)
        .body(Body::default())
        .map_err(|e| e.to_string())
}

fn put_request(authority: &str, token: &str, put: Put) -> Result<hyper::Request<Body>, String> {
    let mut request = hyper::Request::put(put.target)
        .header("host", authority)
        .header("authorization", format!("Bearer {token}"))
        .header("content-length", put.body.len());
    if let Some(tag) = &put.if_match {
        request = request.header("if-match", tag);
    }
    request.body(Body::from(put.body)).map_err(|e| e.to_string())
}

/// Ask over `io`, an open stream to the wheeld whose address is `authority` (`host:port`).
pub async fn get(io: Box<dyn Io>, authority: &str, token: &str, ask: &Ask) -> Result<Reply, String> {
    exchange(io, authority, get_request(authority, token, ask)?).await
}

/// Ask over `io` for a signed link to the file `ask` names (`POST /file/link`): the reply's body
/// is its path on wheeld's address, `/file/link/<id>/<name>`, which serves the file with no token.
pub async fn link(io: Box<dyn Io>, authority: &str, token: &str, ask: &Ask) -> Result<Reply, String> {
    exchange(io, authority, link_request(authority, token, ask)?).await
}

/// Send `put` over `io`, an open stream to the wheeld whose address is `authority`. For a Files
/// pane's file the reply's `etag` is the version written, and a 412 says the file moved on since
/// `if_match`.
pub async fn put(io: Box<dyn Io>, authority: &str, token: &str, put: Put) -> Result<Reply, String> {
    exchange(io, authority, put_request(authority, token, put)?).await
}

/// Send `request` over `io` and read the whole reply.
async fn exchange(io: Box<dyn Io>, authority: &str, request: hyper::Request<Body>) -> Result<Reply, String> {
    let method = request.method().clone();
    let failed = |e: hyper::Error| format!("{method} {authority}: {e}");
    let (mut sender, connection) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(io))
        .await
        .map_err(failed)?;
    tokio::spawn(connection);
    let reply = sender.send_request(request).await.map_err(failed)?;
    read(reply).await.map_err(failed)
}

/// The whole of `reply`.
async fn read(reply: hyper::Response<hyper::body::Incoming>) -> Result<Reply, hyper::Error> {
    let status = reply.status().as_u16();
    let header = |name: &str| reply.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let path = header(FILE_PATH_HEADER).map(|p| from_query_value(&p));
    let mime = header("content-type");
    let etag = header("etag");
    let total = header("content-range").and_then(|r| r.rsplit_once('/')?.1.parse().ok());
    let body = reply.into_body().collect().await?.to_bytes().to_vec();
    Ok(Reply { status, path, mime, etag, total, body })
}

/// How long one request may take, connecting included.
const DEADLINE: Duration = Duration::from_secs(60);

/// The slowest link a body is still given time to cross: 256 KiB a second.
const SLOWEST_UPLOAD: u64 = 256 << 10;

/// How long a `PUT` of `len` bytes may take: [`DEADLINE`], and the body's time at [`SLOWEST_UPLOAD`].
fn put_deadline(len: usize) -> Duration {
    DEADLINE + Duration::from_secs(len as u64 / SLOWEST_UPLOAD)
}

/// Blocking requests this process has open at once. Each holds a connection while it runs, and
/// wheeld refuses a peer's new connections past a limit until they present a credential
/// (`daemon/src/remote.rs`). A request over the cap waits for a place.
const MAX_IN_FLIGHT: usize = 8;

static IN_FLIGHT: Gate = Gate::new(MAX_IN_FLIGHT);

/// A counting gate: `enter` blocks while `cap` places are held.
struct Gate {
    cap: usize,
    held: std::sync::Mutex<usize>,
    freed: std::sync::Condvar,
}

/// One place in a [`Gate`], given back on drop.
struct Place<'a>(&'a Gate);

impl Gate {
    const fn new(cap: usize) -> Self {
        Gate { cap, held: std::sync::Mutex::new(0), freed: std::sync::Condvar::new() }
    }

    fn enter(&self) -> Place<'_> {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        while *held >= self.cap {
            held = self.freed.wait(held).unwrap_or_else(|e| e.into_inner());
        }
        *held += 1;
        Place(self)
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        *self.0.held.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.0.freed.notify_one();
    }
}

/// [`get`] for a caller with no async runtime, to the wheeld whose socket is at `socket_url`
/// (`ws://host:port/ws…`, or `wss://…` secured by `tls`, which trusts `pin`). Blocks until
/// answered, on a connection kept from an earlier request when there is one.
pub fn get_blocking(
    socket_url: &str,
    pin: Option<&str>,
    tls: Option<rustls::ClientConfig>,
    token: &str,
    ask: &Ask,
) -> Result<Reply, String> {
    blocking(socket_url, pin, tls, DEADLINE, |authority| get_request(authority, token, ask))
}

/// [`link`] for a caller with no async runtime, as [`get_blocking`] reaches wheeld.
pub fn link_blocking(
    socket_url: &str,
    pin: Option<&str>,
    tls: Option<rustls::ClientConfig>,
    token: &str,
    ask: &Ask,
) -> Result<Reply, String> {
    blocking(socket_url, pin, tls, DEADLINE, |authority| link_request(authority, token, ask))
}

/// [`put`] for a caller with no async runtime, as [`get_blocking`] reaches wheeld.
pub fn put_blocking(
    socket_url: &str,
    pin: Option<&str>,
    tls: Option<rustls::ClientConfig>,
    token: &str,
    write: Put,
) -> Result<Reply, String> {
    let deadline = put_deadline(write.body.len());
    blocking(socket_url, pin, tls, deadline, |authority| put_request(authority, token, write))
}

/// `GET target` on the wheeld whose socket is at `socket_url`, with its token: a file wheeld
/// serves at a path of its own, such as an MCP server's logo. Blocks until answered.
pub fn get_target_blocking(
    socket_url: &str,
    pin: Option<&str>,
    tls: Option<rustls::ClientConfig>,
    token: &str,
    target: &str,
) -> Result<Reply, String> {
    blocking(socket_url, pin, tls, DEADLINE, |authority| {
        hyper::Request::get(target)
            .header("host", authority)
            .header("authorization", format!("Bearer {token}"))
            .body(Body::default())
            .map_err(|e| e.to_string())
    })
}

/// Send the request `request` makes for the wheeld's `host:port` and read the whole reply, within
/// `deadline`, on a kept connection or a new one that is kept for the next.
fn blocking(
    socket_url: &str,
    pin: Option<&str>,
    tls: Option<rustls::ClientConfig>,
    deadline: Duration,
    request: impl FnOnce(&str) -> Result<hyper::Request<Body>, String>,
) -> Result<Reply, String> {
    let at = Address::of(socket_url)?;
    let peer = at.peer(pin);
    let request = request(&at.authority)?;
    let method = request.method().clone();
    // Waiting for a place is outside the deadline, which counts from the connect.
    let _place = IN_FLIGHT.enter();
    page_runtime()?.block_on(async {
        tokio::time::timeout(deadline, async {
            let (response, mut sender) = reply(&at, &peer, tls, request).await?;
            let read = read(response).await.map_err(|e| format!("{method} {}: {e}", at.authority))?;
            if sender.ready().await.is_ok() {
                keep(peer, sender);
            }
            Ok(read)
        })
        .await
        .map_err(|_| format!("wheeld at {} did not answer in {}s", at.with_port, deadline.as_secs()))?
    })
}

/// Where a wheeld's socket URL says it listens.
struct Address {
    secure: bool,
    /// `host:port` as the URL names it, the `Host` header's value.
    authority: String,
    /// The same with the scheme's port when the URL names none.
    with_port: String,
    host: String,
}

impl Address {
    fn of(socket_url: &str) -> Result<Self, String> {
        let (secure, rest) = match socket_url.split_once("://") {
            Some(("ws", rest)) => (false, rest),
            Some(("wss", rest)) => (true, rest),
            _ => return Err("not a WebSocket address".into()),
        };
        let authority = rest.split(['/', '?']).next().unwrap_or_default().to_owned();
        let with_port = match authority.rsplit_once(':') {
            Some((_, port)) if port.parse::<u16>().is_ok() => authority.clone(),
            _ => format!("{authority}:{}", if secure { 443 } else { 80 }),
        };
        let host = with_port.rsplit_once(':').map_or("", |(host, _)| host).trim_matches(['[', ']']).to_owned();
        Ok(Address { secure, authority, with_port, host })
    }

    /// What a kept connection to it, trusting `pin`, serves.
    fn peer(&self, pin: Option<&str>) -> Peer {
        Peer { secure: self.secure, address: self.with_port.clone(), pin: pin.map(str::to_owned) }
    }

    /// A stream to it: plain TCP, or TLS as `tls` trusts.
    async fn connect(&self, tls: Option<rustls::ClientConfig>) -> Result<Box<dyn Io>, String> {
        let connect = |e: std::io::Error| format!("connect to {}: {e}", self.with_port);
        let tcp = tokio::net::TcpStream::connect(&self.with_port).await.map_err(connect)?;
        // A page's event stream only reads, so a wheeld that vanished without closing is found by the kernel's keepalive.
        crate::net::keep_alive(&tcp).map_err(connect)?;
        Ok(match tls {
            None if self.secure => return Err("a wss:// address needs a TLS configuration".into()),
            None => Box::new(tcp),
            Some(config) => {
                let name = rustls::pki_types::ServerName::try_from(self.host.clone()).map_err(|e| e.to_string())?;
                let connector = tokio_rustls::TlsConnector::from(std::sync::Arc::new(config));
                Box::new(connector.connect(name, tcp).await.map_err(connect)?)
            }
        })
    }
}

/// One request a web page made of wheeld, sent as it is: `target` is the path and query.
#[derive(Clone, Debug, Default)]
pub struct PageRequest {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// What comes back for a [`PageRequest`]: its head once, then its body as it arrives, unframed.
#[derive(Debug, PartialEq)]
pub enum Streamed {
    Head { status: u16, headers: Vec<(String, String)> },
    Chunk(Vec<u8>),
}

/// Ends every [`send_blocking`] its [`Stopped`] is handed to, the one running and any after it,
/// when it is dropped or `stop` is called.
pub struct Stop(std::sync::Arc<Flag>);

#[derive(Default)]
struct Flag {
    set: std::sync::atomic::AtomicBool,
    woken: tokio::sync::Notify,
}

impl Stop {
    pub fn stop(&mut self) {
        self.0.set.store(true, std::sync::atomic::Ordering::SeqCst);
        self.0.woken.notify_waiters();
    }
}

impl Drop for Stop {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What a [`send_blocking`] waits on to end early; one request's hops (a preflight, each redirect) share it.
#[derive(Clone)]
pub struct Stopped(std::sync::Arc<Flag>);

impl Stopped {
    pub fn is_stopped(&self) -> bool {
        self.0.set.load(std::sync::atomic::Ordering::SeqCst)
    }

    async fn fired(&self) {
        loop {
            // Made before the check, so a `stop` between the two still wakes it.
            let woken = self.0.woken.notified();
            if self.is_stopped() {
                return;
            }
            woken.await;
        }
    }
}

/// A pair: drop or stop the first to end the requests holding the second.
pub fn stop_pair() -> (Stop, Stopped) {
    let flag = std::sync::Arc::new(Flag::default());
    (Stop(flag.clone()), Stopped(flag))
}

/// The connections of page requests and blocking requests, kept after a reply for the next one:
/// opening one costs two round trips, and a video asks hundreds of
/// times over. They live on a runtime of their own, which drives them between requests.
static IDLE: std::sync::Mutex<Vec<Idle>> = std::sync::Mutex::new(Vec::new());

/// Idle ones kept per process.
const IDLE_CAP: usize = 4;
const IDLE_FOR: Duration = Duration::from_secs(20);

type Sender = hyper::client::conn::http1::SendRequest<Body>;

/// What a kept connection was made to: it serves only a request that would make the same one.
#[derive(Clone, PartialEq)]
struct Peer {
    secure: bool,
    address: String,
    pin: Option<String>,
}

struct Idle {
    peer: Peer,
    sender: Sender,
    /// Wall time: an `Instant` stands still while a Mac sleeps, and the connection does not survive it.
    since: std::time::SystemTime,
}

fn page_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    static RUNTIME: std::sync::OnceLock<Result<tokio::runtime::Runtime, String>> = std::sync::OnceLock::new();
    RUNTIME
        .get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(1).thread_name("wheel-page net").enable_all().build().map_err(|e| e.to_string()))
        .as_ref()
        .map_err(Clone::clone)
}

fn idle() -> std::sync::MutexGuard<'static, Vec<Idle>> {
    let mut idle = IDLE.lock().unwrap_or_else(|e| e.into_inner());
    idle.retain(|i| !i.sender.is_closed() && i.since.elapsed().is_ok_and(|age| age < IDLE_FOR));
    idle
}

fn kept(peer: &Peer) -> Option<Sender> {
    let mut idle = idle();
    let at = idle.iter().rposition(|i| i.peer == *peer)?;
    Some(idle.remove(at).sender)
}

fn keep(peer: Peer, sender: Sender) {
    let mut idle = idle();
    if idle.len() >= IDLE_CAP {
        idle.remove(0);
    }
    idle.push(Idle { peer, sender, since: std::time::SystemTime::now() });
    drop(idle);
    // Closed on time, not at the next request: a process that asks nothing more would hold them open.
    tokio::spawn(async {
        tokio::time::sleep(IDLE_FOR).await;
        drop(self::idle());
    });
}

/// Send `request` on a kept connection to `peer`, or a new one, and hand back the reply and the
/// connection it came on.
async fn reply(at: &Address, peer: &Peer, tls: Option<rustls::ClientConfig>, request: hyper::Request<Body>) -> Result<(hyper::Response<hyper::body::Incoming>, Sender), String> {
    let method = request.method().clone();
    let failed = |e: hyper::Error| format!("{method} {}: {e}", at.authority);
    let mut request = request;
    let mut reused = kept(peer);
    if let Some(sender) = reused.as_mut() {
        if sender.ready().await.is_err() {
            reused = None;
        }
    }
    if let Some(mut sender) = reused {
        // wheeld may close a kept connection just as it is used. A request never written comes back
        // to be sent again, and one that changes nothing may be sent twice (RFC 9110 9.2.2).
        let again = matches!(method, hyper::Method::GET | hyper::Method::HEAD | hyper::Method::OPTIONS).then(|| request.clone());
        match sender.try_send_request(request).await {
            Ok(reply) => return Ok((reply, sender)),
            Err(mut e) => match e.take_message().or(again) {
                Some(unsent) => request = unsent,
                None => return Err(failed(e.into_error())),
            },
        }
    }
    let io = at.connect(tls).await?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(io)).await.map_err(failed)?;
    tokio::spawn(connection);
    let reply = sender.send_request(request).await.map_err(failed)?;
    Ok((reply, sender))
}

/// Send `send` to the wheeld whose socket is at `socket_url` (secured by `tls`, which trusts
/// `pin`), with `token`, handing `on` the reply's head and then each piece of its body. Blocks
/// until the body ends, the request fails or `stopped` fires; the connect and the head must come
/// within [`DEADLINE`], the body may take as long as it runs (a page's event stream never ends).
pub fn send_blocking(
    socket_url: &str,
    pin: Option<&str>,
    tls: Option<rustls::ClientConfig>,
    token: &str,
    send: PageRequest,
    stopped: &Stopped,
    mut on: impl FnMut(Streamed),
) -> Result<(), String> {
    let at = Address::of(socket_url)?;
    let peer = at.peer(pin);
    let method = hyper::Method::from_bytes(send.method.as_bytes()).map_err(|e| e.to_string())?;
    let mut request = hyper::Request::builder().method(method.clone()).uri(&send.target).header("host", &at.authority).header("authorization", format!("Bearer {token}"));
    for (name, value) in &send.headers {
        request = request.header(name, value);
    }
    if !send.body.is_empty() {
        request = request.header("content-length", send.body.len());
    }
    let request = request.body(http_body_util::Full::new(hyper::body::Bytes::from(send.body))).map_err(|e| e.to_string())?;
    let failed = |e: hyper::Error| format!("{method} {}: {e}", at.authority);
    page_runtime()?.block_on(async {
        // A stopped request is not sent at all, however ready a kept connection is.
        if stopped.is_stopped() {
            return Ok(());
        }
        let head = reply(&at, &peer, tls, request);
        let (reply, mut sender) = tokio::select! {
            _ = stopped.fired() => return Ok(()),
            reply = tokio::time::timeout(DEADLINE, head) => reply.map_err(|_| format!("wheeld at {} did not answer in {}s", at.with_port, DEADLINE.as_secs()))??,
        };
        let headers = reply.headers().iter().filter_map(|(k, v)| Some((k.as_str().to_owned(), v.to_str().ok()?.to_owned()))).collect();
        on(Streamed::Head { status: reply.status().as_u16(), headers });
        let mut body = reply.into_body();
        loop {
            let frame = tokio::select! {
                // A stop wins over a connection that failed at the same moment.
                biased;
                // A connection left mid-body is dropped with its sender.
                _ = stopped.fired() => return Ok(()),
                frame = body.frame() => frame,
            };
            match frame {
                None => break,
                Some(Err(e)) => return Err(failed(e)),
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data() {
                        on(Streamed::Chunk(data.to_vec()));
                    }
                }
            }
        }
        if sender.ready().await.is_ok() {
            keep(peer, sender);
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_large_put_is_given_time_for_its_body() {
        assert_eq!(super::put_deadline(10), super::DEADLINE);
        assert_eq!(super::put_deadline(500 << 20).as_secs(), 60 + 2000);
    }

    use super::{Gate, PageRequest, Streamed, send_blocking, stop_pair};
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A server that answers one request with `reply` and hands back what it was sent.
    fn serve_once(reply: &'static [u8]) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut got = vec![0u8; 4096];
            let n = stream.read(&mut got).unwrap();
            stream.write_all(reply).unwrap();
            String::from_utf8_lossy(&got[..n]).into_owned()
        });
        (url, handle)
    }

    #[test]
    fn a_page_request_sends_its_method_headers_and_token_and_streams_the_unframed_body() {
        let (url, server) = serve_once(b"HTTP/1.1 201 Created\r\ncontent-type: text/plain\r\ntransfer-encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n there\r\n0\r\n\r\n");
        let (_stop, stopped) = stop_pair();
        let mut got = vec![];
        let send = PageRequest { method: "POST".into(), target: "/artifacts/p1/save?x=1".into(), headers: vec![("x-page".into(), "yes".into())], body: b"{}".to_vec() };
        send_blocking(&url, None, None, "tok", send, &stopped, |s| got.push(s)).unwrap();
        let sent = server.join().unwrap();
        assert!(sent.starts_with("POST /artifacts/p1/save?x=1 HTTP/1.1\r\n"), "{sent}");
        assert!(sent.contains("authorization: Bearer tok") && sent.contains("x-page: yes") && sent.ends_with("{}"), "{sent}");
        let Streamed::Head { status, headers } = &got[0] else { panic!("{got:?}") };
        assert_eq!(*status, 201);
        assert!(headers.contains(&("content-type".into(), "text/plain".into())));
        let body: Vec<u8> = got[1..].iter().flat_map(|s| match s { Streamed::Chunk(c) => c.clone(), _ => vec![] }).collect();
        assert_eq!(body, b"hello there");
    }

    #[test]
    fn stopping_ends_a_body_that_never_ends() {
        let (url, _server) = serve_once(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n6\r\ndata:\n\r\n");
        let (stop, stopped) = stop_pair();
        let stop = std::sync::Mutex::new(Some(stop));
        let mut chunks = 0;
        send_blocking(&url, None, None, "tok", PageRequest { method: "GET".into(), target: "/e".into(), ..Default::default() }, &stopped, |s| {
            if matches!(s, Streamed::Chunk(_)) {
                chunks += 1;
                // The first event arrived and the server hung up: the page goes away, and that is no error.
                std::thread::sleep(std::time::Duration::from_millis(50));
                drop(stop.lock().unwrap().take());
            }
        })
        .unwrap();
        assert_eq!(chunks, 1);
    }

    #[test]
    fn a_stopped_request_sends_no_later_hop() {
        // A listener that never answers: a hop sent to it would wait out the deadline.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let (mut stop, stopped) = stop_pair();
        stop.stop();
        let started = std::time::Instant::now();
        let mut got = 0;
        send_blocking(&url, None, None, "tok", PageRequest { method: "GET".into(), target: "/next".into(), ..Default::default() }, &stopped, |_| got += 1).unwrap();
        assert!(stopped.is_stopped() && got == 0 && started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn a_second_request_uses_the_first_connection_and_a_closed_one_is_replaced() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        // Two answers on the first connection, which then closes; one on a second.
        let server = std::thread::spawn(move || {
            for answers in [2, 1] {
                let (mut stream, _) = listener.accept().unwrap();
                for _ in 0..answers {
                    let mut got = vec![0u8; 4096];
                    assert!(stream.read(&mut got).unwrap() > 0);
                    stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok").unwrap();
                }
            }
        });
        for n in 0..3 {
            let (_stop, stopped) = stop_pair();
            let mut body = vec![];
            send_blocking(&url, None, None, "tok", PageRequest { method: "GET".into(), target: "/a".into(), ..Default::default() }, &stopped, |s| {
                if let Streamed::Chunk(c) = s {
                    body.extend(c);
                }
            })
            .unwrap();
            assert_eq!(body, b"ok", "request {n}");
        }
        server.join().unwrap();
    }

    #[test]
    fn two_blocking_fetches_use_one_connection() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        // Every request is answered on the one connection accepted: a second would never be.
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            (0..3)
                .map(|_| {
                    let mut got = vec![0u8; 4096];
                    let n = stream.read(&mut got).unwrap();
                    stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok").unwrap();
                    String::from_utf8_lossy(&got[..n]).into_owned()
                })
                .collect::<Vec<_>>()
        });
        let ask = super::Ask { path: "/a.png".into(), ..Default::default() };
        for _ in 0..2 {
            assert_eq!(super::get_blocking(&url, None, None, "tok", &ask).unwrap().body, b"ok");
        }
        let write = super::Put { target: "/render/1".into(), if_match: None, body: b"png".to_vec() };
        assert_eq!(super::put_blocking(&url, None, None, "tok", write).unwrap().status, 200);
        let sent = server.join().unwrap();
        assert!(sent[0].starts_with("GET /file?") && sent[2].starts_with("PUT /render/1 "), "{sent:?}");
    }

    #[test]
    fn a_put_the_server_read_and_never_answered_is_not_sent_again() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        // Answers one fetch, then reads the write on the same connection and hangs up.
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut got = vec![0u8; 4096];
            assert!(stream.read(&mut got).unwrap() > 0);
            stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok").unwrap();
            let n = stream.read(&mut got).unwrap();
            (String::from_utf8_lossy(&got[..n]).into_owned(), listener)
        });
        super::get_blocking(&url, None, None, "tok", &super::Ask { path: "/a.png".into(), ..Default::default() }).unwrap();
        let write = super::Put { target: "/render/1".into(), if_match: None, body: b"png".to_vec() };
        assert!(super::put_blocking(&url, None, None, "tok", write).is_err());
        let (sent, listener) = server.join().unwrap();
        assert!(sent.starts_with("PUT /render/1 "), "{sent}");
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_err(), "the write was sent again on a new connection");
    }

    #[test]
    fn gate_never_holds_more_than_its_cap() {
        let gate = Gate::new(3);
        let (now, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|s| {
            for _ in 0..24 {
                s.spawn(|| {
                    let _place = gate.enter();
                    let held = now.fetch_add(1, Ordering::SeqCst) + 1;
                    most.fetch_max(held, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    now.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        assert_eq!(most.load(Ordering::SeqCst), 3);
        assert_eq!(*gate.held.lock().unwrap(), 0);
    }
}
