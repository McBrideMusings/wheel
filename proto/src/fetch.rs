//! A client's file bytes over HTTP on its wheeld's address, with the same token and the same TLS
//! trust as that client's socket: `GET /file` reads a picture or video on wheeld's machine, and
//! `PUT /render/<id>` answers a render with the picture or movie the client made.

use std::time::Duration;

use http_body_util::BodyExt;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::hosts::{file_target, from_query_value, FILE_PATH_HEADER};

/// The stream under a request: plain TCP, TLS or an ssh forwarding's Unix socket.
pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// One file asked for. A relative `path` is read against `cwd`.
#[derive(Clone, Debug, Default)]
pub struct Ask {
    pub path: String,
    pub cwd: Option<String>,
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

/// Ask over `io`, an open stream to the wheeld whose address is `authority` (`host:port`).
pub async fn get(io: Box<dyn Io>, authority: &str, token: &str, ask: &Ask) -> Result<Reply, String> {
    let mut request = hyper::Request::get(file_target(&ask.path, ask.cwd.as_deref()))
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
    let failed = |e: hyper::Error| format!("GET from {authority}: {e}");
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

/// Send `body` as `PUT target` over `io`, an open stream to the wheeld whose address is
/// `authority`: wheeld's status and the text it answered with.
pub async fn put(io: Box<dyn Io>, authority: &str, token: &str, target: &str, body: Vec<u8>) -> Result<(u16, String), String> {
    let request = hyper::Request::put(target)
        .header("host", authority)
        .header("authorization", format!("Bearer {token}"))
        .header("content-length", body.len())
        .body(http_body_util::Full::new(hyper::body::Bytes::from(body)))
        .map_err(|e| e.to_string())?;
    let failed = |e: hyper::Error| format!("PUT to {authority}: {e}");
    let (mut sender, connection) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(io))
        .await
        .map_err(failed)?;
    tokio::spawn(connection);
    let reply = sender.send_request(request).await.map_err(failed)?;
    let status = reply.status().as_u16();
    let text = reply.into_body().collect().await.map_err(failed)?.to_bytes();
    Ok((status, String::from_utf8_lossy(&text).trim().to_owned()))
}

/// How long one request may take, connecting included.
const DEADLINE: Duration = Duration::from_secs(60);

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

/// [`put`] for a caller with no async runtime, as [`get_blocking`] reaches wheeld.
pub fn put_blocking(
    socket_url: &str,
    tls: Option<rustls::ClientConfig>,
    token: &str,
    target: &str,
    body: Vec<u8>,
) -> Result<(u16, String), String> {
    blocking(socket_url, tls, async |io, authority| put(io, authority, token, target, body).await)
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
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    let with_port = match authority.rsplit_once(':') {
        Some((_, port)) if port.parse::<u16>().is_ok() => authority.to_owned(),
        _ => format!("{authority}:{}", if secure { 443 } else { 80 }),
    };
    let host = with_port.rsplit_once(':').map_or("", |(host, _)| host).trim_matches(['[', ']']).to_owned();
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
            request(io, authority).await
        })
        .await
        .map_err(|_| format!("wheeld at {with_port} did not answer in {}s", DEADLINE.as_secs()))?
    })
}
