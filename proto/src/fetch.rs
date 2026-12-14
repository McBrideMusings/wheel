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

/// Ask over `io`, an open stream to the wheeld whose address is `authority` (`host:port`).
pub async fn get(io: Box<dyn Io>, authority: &str, token: &str, ask: &Ask) -> Result<Reply, String> {
    let mut request = hyper::Request::get(target(ask))
        .header("host", authority)
        .header("authorization", format!("Bearer {token}"));
    if let Some(tag) = &ask.unless {
        request = request.header("if-none-match", tag);
    }
    if let Some((first, last)) = ask.range {
        request = request.header("range", format!("bytes={first}-{last}"));
    }
    let request = request
        .body(http_body_util::Empty::<hyper::body::Bytes>::new())
        .map_err(|e| e.to_string())?;
    exchange(io, authority, request).await
}

/// Ask over `io` for a signed link to the file `ask` names (`POST /file/link`): the reply's body
/// is its path on wheeld's address, `/file/link/<id>/<name>`, which serves the file with no token.
pub async fn link(io: Box<dyn Io>, authority: &str, token: &str, ask: &Ask) -> Result<Reply, String> {
    let target = target(ask).replacen("/file?", "/file/link?", 1);
    let request = hyper::Request::post(target)
        .header("host", authority)
        .header("authorization", format!("Bearer {token}"))
        .header("content-length", 0)
        .body(http_body_util::Empty::<hyper::body::Bytes>::new())
        .map_err(|e| e.to_string())?;
    exchange(io, authority, request).await
}

/// Send `put` over `io`, an open stream to the wheeld whose address is `authority`. For a Files
/// pane's file the reply's `etag` is the version written, and a 412 says the file moved on since
/// `if_match`.
pub async fn put(io: Box<dyn Io>, authority: &str, token: &str, put: Put) -> Result<Reply, String> {
    let mut request = hyper::Request::put(put.target)
        .header("host", authority)
        .header("authorization", format!("Bearer {token}"))
        .header("content-length", put.body.len());
    if let Some(tag) = &put.if_match {
        request = request.header("if-match", tag);
    }
    let request = request
        .body(http_body_util::Full::new(hyper::body::Bytes::from(put.body)))
        .map_err(|e| e.to_string())?;
    exchange(io, authority, request).await
}

/// Send `request` over `io` and read the whole reply.
async fn exchange<B>(io: Box<dyn Io>, authority: &str, request: hyper::Request<B>) -> Result<Reply, String>
where
    B: hyper::body::Body + Send + 'static,
    B::Data: Send,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let method = request.method().clone();
    let failed = |e: hyper::Error| format!("{method} {authority}: {e}");
    let (mut sender, connection) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(io))
        .await
        .map_err(failed)?;
    tokio::spawn(connection);
    let reply = sender.send_request(request).await.map_err(failed)?;
    let status = reply.status().as_u16();
    let header = |name: &str| reply.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let path = header(FILE_PATH_HEADER).map(|p| from_query_value(&p));
    let mime = header("content-type");
    let etag = header("etag");
    let total = header("content-range").and_then(|r| r.rsplit_once('/')?.1.parse().ok());
    let body = reply.into_body().collect().await.map_err(failed)?.to_bytes().to_vec();
    Ok(Reply { status, path, mime, etag, total, body })
}

/// How long one request may take, connecting included.
const DEADLINE: Duration = Duration::from_secs(60);

/// Blocking requests this process has open at once. Each opens its own connection, and wheeld
/// refuses a peer's connections past `MAX_PER_PEER` (16, daemon/src/remote.rs), which the socket,
/// video ranges and other windows also use; a page of thumbnails asked together went past it and
/// the refused ones failed with `tls handshake eof`. A request over the cap waits for a place.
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
/// (`ws://host:port/ws…`, or `wss://…` secured by `tls`). Blocks until answered.
pub fn get_blocking(
    socket_url: &str,
    tls: Option<rustls::ClientConfig>,
    token: &str,
    ask: &Ask,
) -> Result<Reply, String> {
    blocking(socket_url, tls, async |io, authority| get(io, authority, token, ask).await)
}

/// [`link`] for a caller with no async runtime, as [`get_blocking`] reaches wheeld.
pub fn link_blocking(
    socket_url: &str,
    tls: Option<rustls::ClientConfig>,
    token: &str,
    ask: &Ask,
) -> Result<Reply, String> {
    blocking(socket_url, tls, async |io, authority| link(io, authority, token, ask).await)
}

/// [`put`] for a caller with no async runtime, as [`get_blocking`] reaches wheeld.
pub fn put_blocking(
    socket_url: &str,
    tls: Option<rustls::ClientConfig>,
    token: &str,
    write: Put,
) -> Result<Reply, String> {
    blocking(socket_url, tls, async |io, authority| put(io, authority, token, write).await)
}

/// Open a stream to the wheeld whose socket is at `socket_url` and run `request` on it, on a
/// runtime of its own, within [`DEADLINE`].
fn blocking<T>(
    socket_url: &str,
    tls: Option<rustls::ClientConfig>,
    request: impl AsyncFnOnce(Box<dyn Io>, &str) -> Result<T, String>,
) -> Result<T, String> {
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
    // Waiting for a place is outside DEADLINE: the 60 s count from the connect.
    let _place = IN_FLIGHT.enter();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        tokio::time::timeout(DEADLINE, async {
            let connect = |e: std::io::Error| format!("connect to {with_port}: {e}");
            let tcp = tokio::net::TcpStream::connect(&with_port).await.map_err(connect)?;
            let io: Box<dyn Io> = match tls {
                None if secure => return Err("a wss:// address needs a TLS configuration".into()),
                None => Box::new(tcp),
                Some(config) => {
                    let name = rustls::pki_types::ServerName::try_from(host).map_err(|e| e.to_string())?;
                    let connector = tokio_rustls::TlsConnector::from(std::sync::Arc::new(config));
                    Box::new(connector.connect(name, tcp).await.map_err(connect)?)
                }
            };
            request(io, &authority).await
        })
        .await
        .map_err(|_| format!("wheeld at {with_port} did not answer in {}s", DEADLINE.as_secs()))?
    })
}

#[cfg(test)]
mod tests {
    use super::Gate;
    use std::sync::atomic::{AtomicUsize, Ordering};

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
