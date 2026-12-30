//! The remote listener: the same routes as the local one, over TLS with a self-signed certificate
//! that a client pins by fingerprint. Off unless the `remote.listen` setting names an address.
//!
//! The certificate and its key live in the instance directory and are made once, so the
//! fingerprint a client pinned stays valid across restarts. Its subject names are the machine's
//! interface addresses and hostname as they were when it was made; a client pins the fingerprint
//! and checks no name.
//!
//! The certificate follows Apple's rules for TLS servers, which an iPhone enforces: a server
//! authentication usage, and a validity of at most 398 days. It is made again once it is a year
//! old, and a phone pairs again with the new fingerprint.

use std::collections::HashMap;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use rustls_pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, OwnedSemaphorePermit, Semaphore};
use tokio_rustls::{server::TlsStream, TlsAcceptor};

use crate::AppState;

const CERT_FILE: &str = "remote-cert.pem";
const KEY_FILE: &str = "remote-key.pem";

/// A certificate is valid from yesterday (clock skew) to this many days from today; Apple accepts
/// at most 398 days.
const VALID_DAYS: i64 = 396;
/// A certificate older than this is replaced, well inside its validity.
const RENEW_AFTER: std::time::Duration = std::time::Duration::from_secs(365 * 86_400);

/// A bound remote listener, as `remote_info` reports it.
pub(crate) enum Remote {
    /// Listening.
    Up {
        listen: String,
        port: u16,
        fingerprint: String,
    },
    /// `remote.listen` is set and the listener did not start; the reason.
    Failed { listen: String, why: String },
}

/// The certificate and key the listener presents.
struct Identity {
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
}

pub use wheel_proto::tls::fingerprint;

/// The identity saved in `dir`, made first if either file is missing.
fn identity(dir: &Path) -> anyhow::Result<Identity> {
    let (cert_path, key_path) = (dir.join(CERT_FILE), dir.join(KEY_FILE));
    let fresh = cert_path
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|made| made.elapsed().ok())
        .is_some_and(|age| age < RENEW_AFTER);
    if !fresh || !key_path.exists() {
        make(&cert_path, &key_path)?;
    }
    let cert = CertificateDer::from_pem_file(&cert_path)
        .with_context(|| format!("reading {}", cert_path.display()))?;
    let key = PrivateKeyDer::from_pem_file(&key_path)
        .with_context(|| format!("reading {}", key_path.display()))?;
    Ok(Identity { cert, key })
}

fn make(cert_path: &Path, key_path: &Path) -> anyhow::Result<()> {
    let mut names = vec!["localhost".to_string(), "127.0.0.1".into(), "::1".into()];
    names.extend(local_addresses());
    // A name rcgen refuses (a non-ASCII hostname) is left out: a client pins the fingerprint and
    // checks no name.
    names.extend(hostname().filter(|h| rcgen::CertificateParams::new(vec![h.clone()]).is_ok()));
    names.sort();
    names.dedup();
    let key = rcgen::KeyPair::generate()?;
    let mut params = rcgen::CertificateParams::new(names.clone())?;
    let (from, to) = (civil_date(-1), civil_date(VALID_DAYS));
    params.not_before = rcgen::date_time_ymd(from.0, from.1, from.2);
    params.not_after = rcgen::date_time_ymd(to.0, to.1, to.2);
    params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let cert = params.self_signed(&key)?;
    // Each through a rename, so a crash leaves a whole file or none, never a half-written pair
    // `identity` would then trust.
    write_private(key_path, key.serialize_pem().as_bytes())?;
    let part = cert_path.with_extension("pem.part");
    std::fs::write(&part, cert.pem())?;
    std::fs::rename(&part, cert_path)?;
    tracing::info!(cert = %cert_path.display(), names = ?names, fingerprint = %fingerprint(cert.der()), "remote certificate made");
    Ok(())
}

/// The UTC calendar date `days` from today as (year, month, day).
fn civil_date(days: i64) -> (i32, u8, u8) {
    let today = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64 / 86_400);
    // Howard Hinnant's civil-from-days.
    let z = today + days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        (yoe + era * 400 + i64::from(month <= 2)) as i32,
        month as u8,
        day as u8,
    )
}

fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    Ok(crate::private_file::write_through(&path.with_extension("pem.part"), path, bytes)?)
}

pub(crate) fn hostname() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is 256 writable bytes and the length passed is 256.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let name = String::from_utf8_lossy(&buf[..end]).into_owned();
    (!name.is_empty()).then_some(name)
}

/// The address of every network interface that is up, other than IPv6 link-local ones (which need
/// a scope id to dial). Loopback is included.
fn local_addresses() -> Vec<String> {
    let mut found = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `list` is a valid out-pointer; the list it receives is freed below.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return found;
    }
    let mut at = list;
    while !at.is_null() {
        // SAFETY: `at` is a node of the list getifaddrs returned, not yet freed.
        let entry = unsafe { &*at };
        at = entry.ifa_next;
        if entry.ifa_flags & libc::IFF_UP as u32 == 0 || entry.ifa_addr.is_null() {
            continue;
        }
        // SAFETY: `ifa_addr` is non-null and points at a sockaddr of the family it declares.
        let ip = unsafe {
            match i32::from((*entry.ifa_addr).sa_family) {
                libc::AF_INET => {
                    let sin = &*(entry.ifa_addr as *const libc::sockaddr_in);
                    Some(IpAddr::from(sin.sin_addr.s_addr.to_ne_bytes()))
                }
                libc::AF_INET6 => {
                    let sin6 = &*(entry.ifa_addr as *const libc::sockaddr_in6);
                    Some(IpAddr::from(sin6.sin6_addr.s6_addr))
                }
                _ => None,
            }
        };
        if let Some(ip) = ip {
            let link_local = matches!(ip, IpAddr::V6(v6) if v6.segments()[0] & 0xffc0 == 0xfe80);
            if !link_local {
                found.push(ip.to_string());
            }
        }
    }
    // SAFETY: `list` came from getifaddrs and is freed once.
    unsafe { libc::freeifaddrs(list) };
    found
}

/// Connections the listener holds at once that no credential has been presented on, handshaking or
/// served. A connection a paired device authenticates on stops counting.
const MAX_CONNECTIONS: usize = 64;

/// Of those, the ones one peer address may hold, so one host cannot fill [`MAX_CONNECTIONS`].
const MAX_PER_PEER: usize = 16;

/// Connections from one address that wait, unserved, for a place under the limits: a client
/// reconnecting dials every terminal and page before any of them has presented its credential.
const MAX_LINE_PER_PEER: usize = 128;

/// The same across every address.
const MAX_LINE: usize = 4 * MAX_LINE_PER_PEER;

/// Wrong tokens one peer address may present within [`FAILURE_WINDOW`] before it is refused.
const MAX_FAILURES: usize = 5;

/// How far back a peer's wrong tokens count, and how long it is refused once it reaches
/// [`MAX_FAILURES`].
const FAILURE_WINDOW: Duration = Duration::from_secs(60);

use wheel_proto::net::keep_alive;

/// One connection's place under [`MAX_CONNECTIONS`] and [`MAX_PER_PEER`], given back when the last
/// holder drops it, or once [`Place::prove`] says it needs none.
pub(crate) struct Place(Mutex<Option<[OwnedSemaphorePermit; 2]>>);

pub(crate) type Slot = Arc<Place>;

/// A connection that may hold a [`Slot`].
pub(crate) trait Seated {
    fn slot(&self) -> Option<Slot>;
}

impl Place {
    /// A paired device authenticated on this connection: it no longer counts against either limit.
    pub(crate) fn prove(&self) {
        self.0.lock().unwrap().take();
    }
}

/// One address's places, and its line for them.
struct Address {
    places: Arc<Semaphore>,
    line: Arc<Semaphore>,
}

/// The places a listener's connections take.
#[derive(Clone)]
pub(crate) struct Slots {
    all: Arc<Semaphore>,
    line: Arc<Semaphore>,
    peers: Arc<Mutex<HashMap<IpAddr, Address>>>,
}

impl Default for Slots {
    fn default() -> Self {
        Slots {
            all: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            line: Arc::new(Semaphore::new(MAX_LINE)),
            peers: Arc::default(),
        }
    }
}

impl Slots {
    /// A place for a connection from `ip`: held at once when one is free, else after a wait of at
    /// most [`HANDSHAKE_WAIT`]. None, logged, when the line is full or the wait runs out.
    pub(crate) fn take(&self, ip: IpAddr) -> Option<impl Future<Output = Option<Slot>> + Send> {
        let (places, line) = {
            let mut peers = self.peers.lock().unwrap();
            // A permit holds its semaphore, so one only the map holds has nobody on it.
            peers.retain(|_, a| Arc::strong_count(&a.places) > 1 || Arc::strong_count(&a.line) > 1);
            let address = peers.entry(ip).or_insert_with(|| Address {
                places: Arc::new(Semaphore::new(MAX_PER_PEER)),
                line: Arc::new(Semaphore::new(MAX_LINE_PER_PEER)),
            });
            (address.places.clone(), address.line.clone())
        };
        let all = self.all.clone();
        let free = places.clone().try_acquire_owned().ok().zip(all.clone().try_acquire_owned().ok());
        let waiting = match free {
            Some(_) => None,
            None => {
                let Ok(own) = line.try_acquire_owned() else {
                    tracing::warn!(%ip, max = MAX_LINE_PER_PEER, "connection refused: peer's line is full");
                    return None;
                };
                let Ok(any) = self.line.clone().try_acquire_owned() else {
                    tracing::warn!(%ip, max = MAX_LINE, "connection refused: the listener's line is full");
                    return None;
                };
                Some((own, any))
            }
        };
        Some(async move {
            if let Some((own, any)) = free {
                return Some(Arc::new(Place(Mutex::new(Some([own, any])))));
            }
            let _waiting = waiting;
            let deadline = tokio::time::Instant::now() + HANDSHAKE_WAIT;
            let Ok(Ok(own)) = tokio::time::timeout_at(deadline, places.acquire_owned()).await else {
                tracing::warn!(%ip, max = MAX_PER_PEER, "connection refused: peer at its connection limit");
                return None;
            };
            let Ok(Ok(any)) = tokio::time::timeout_at(deadline, all.acquire_owned()).await else {
                tracing::warn!(%ip, max = MAX_CONNECTIONS, "connection refused: at the connection limit");
                return None;
            };
            Some(Arc::new(Place(Mutex::new(Some([own, any])))))
        })
    }
}

/// How long a connection has to finish its TLS handshake.
pub(crate) const HANDSHAKE_WAIT: Duration = Duration::from_secs(10);

/// A TLS connection that holds its [`Slot`] until it closes.
struct Held {
    io: TlsStream<TcpStream>,
    slot: Slot,
}

impl Seated for Held {
    fn slot(&self) -> Option<Slot> {
        Some(self.slot.clone())
    }
}

impl AsyncRead for Held {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl AsyncWrite for Held {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.io).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }
}

/// A listener that completes each connection's TLS handshake on a task of its own, so one client
/// that stalls its handshake holds up no other, and bounds what it holds by [`Slots`].
struct TlsListener {
    local: SocketAddr,
    ready: mpsc::Receiver<(Held, SocketAddr)>,
}

impl TlsListener {
    fn new(listener: TcpListener, acceptor: TlsAcceptor) -> std::io::Result<Self> {
        let local = listener.local_addr()?;
        let (tx, ready) = mpsc::channel(16);
        let slots = Slots::default();
        tokio::spawn(async move {
            loop {
                let (tcp, peer) = match listener.accept().await {
                    Ok(accepted) => accepted,
                    Err(e) => {
                        tracing::warn!(error = %e, "remote accept failed");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                // As the local listener does: small frames answered one by one go out at once.
                let _ = tcp.set_nodelay(true);
                // A laptop or phone that sleeps or leaves the network never closes its sockets:
                // the kernel's keepalive finds it gone, the connection ends, and its slot is freed.
                if let Err(e) = keep_alive(&tcp) {
                    tracing::warn!(%peer, error = %e, "cannot set keepalive on a remote connection; a vanished peer keeps its slot");
                }
                let Some(place) = slots.take(peer.ip()) else { continue };
                let (acceptor, tx) = (acceptor.clone(), tx.clone());
                tokio::spawn(async move {
                    let Some(slot) = place.await else { return };
                    let handshake =
                        tokio::time::timeout(HANDSHAKE_WAIT, acceptor.accept(tcp)).await;
                    match handshake {
                        Ok(Ok(io)) => {
                            tracing::debug!(%peer, "remote connection accepted");
                            let _ = tx.send((Held { io, slot }, peer)).await;
                        }
                        Ok(Err(e)) => {
                            tracing::warn!(%peer, error = %e, "remote tls handshake failed")
                        }
                        Err(_) => tracing::warn!(%peer, "remote tls handshake timed out"),
                    }
                });
            }
        });
        Ok(Self { local, ready })
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = Held;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        // The accepting task owns the sender for the life of the process.
        self.ready
            .recv()
            .await
            .expect("the remote accept task ended")
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(self.local)
    }
}

/// The peer of a TLS connection. axum can hand handlers a `ConnectInfo<SocketAddr>` only for a
/// plain TCP listener, so the remote routes read this and [`as_socket_addr`] republishes it as the
/// `ConnectInfo<SocketAddr>` the handlers ask for.
#[derive(Clone, Copy)]
struct Peer {
    addr: SocketAddr,
    /// Which connection this is, for [`crate::server::Listener::Remote`].
    id: u64,
}

async fn as_socket_addr(
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<Peer>,
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    request.extensions_mut().insert(crate::server::Listener::Remote(peer.id));
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(peer.addr));
    next.run(request).await
}

/// The wrong tokens each peer address has presented lately. A peer that reaches [`MAX_FAILURES`]
/// inside [`FAILURE_WINDOW`] has every request refused that does not carry a device's credential,
/// until the oldest of them ages out. A credential is 256 random bits, so letting a correct one
/// through tells a guesser nothing it can use, and another machine using this address cannot lock
/// the device out; a pairing token is short, so pairing waits out the block.
#[derive(Default)]
struct Throttle {
    failures: Mutex<HashMap<IpAddr, Vec<Instant>>>,
}

/// `app` behind the wrong-token limit, for a listener that other machines reach. Its routes must
/// see the peer's address as `ConnectInfo<SocketAddr>`.
pub(crate) fn limited(app: axum::Router, state: &Arc<AppState>) -> axum::Router {
    app.layer(axum::middleware::from_fn_with_state(
        (Arc::new(Throttle::default()), state.clone()),
        throttle,
    ))
}

impl Throttle {
    /// Whether `peer` has used up its wrong tokens.
    fn blocked(&self, peer: IpAddr, now: Instant) -> bool {
        let mut failures = self.failures.lock().unwrap();
        let Some(recent) = failures.get_mut(&peer) else {
            return false;
        };
        recent.retain(|at| now.duration_since(*at) < FAILURE_WINDOW);
        if recent.is_empty() {
            failures.remove(&peer);
            return false;
        }
        recent.len() >= MAX_FAILURES
    }

    /// Count one wrong token from `peer`, forgetting every peer whose failures have all aged out.
    fn failed(&self, peer: IpAddr, now: Instant) {
        let mut failures = self.failures.lock().unwrap();
        failures.retain(|_, recent| {
            recent.retain(|at| now.duration_since(*at) < FAILURE_WINDOW);
            !recent.is_empty()
        });
        failures.entry(peer).or_default().push(now);
    }
}

/// Refuse a blocked peer with 429, and count each 401 earned by a request that presented a token. Covers
/// every route on the remote listener: the socket, pairing and the pane pages.
async fn throttle(
    axum::extract::State((throttle, state)): axum::extract::State<(Arc<Throttle>, Arc<AppState>)>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<SocketAddr>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let ip = peer.ip();
    let presents_token = request
        .headers()
        .contains_key(axum::http::header::AUTHORIZATION)
        || request.headers().contains_key(axum::http::header::COOKIE)
        || request.uri().query().is_some_and(|q| {
            q.split('&')
                .any(|kv| kv.starts_with("token=") || kv.starts_with("pair="))
        });
    let refused = throttle.blocked(ip, Instant::now()) && {
        let query = request.uri().query().unwrap_or_default();
        ![crate::uploads::bearer(request.headers()), crate::web::cookie_token(request.headers())]
            .into_iter()
            .flatten()
            .chain(query.split('&').filter_map(|kv| kv.strip_prefix("token=")))
            .any(|token| state.devices.issued(token))
    };
    if refused {
        tracing::warn!(%peer, "remote request refused: too many wrong tokens");
        return axum::response::IntoResponse::into_response(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
        );
    }
    let response = next.run(request).await;
    if presents_token && response.status() == axum::http::StatusCode::UNAUTHORIZED {
        throttle.failed(ip, Instant::now());
    }
    response
}

/// Bind `listen`, present the identity kept in `dir`, and serve the daemon's routes on it from a
/// task of its own. Records the listener on `state` for `remote_info`. Returns the bound address.
pub async fn start(state: &Arc<AppState>, listen: &str, dir: &Path) -> anyhow::Result<SocketAddr> {
    let identity = identity(dir)?;
    let fingerprint = fingerprint(&identity.cert);
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![identity.cert], identity.key)?;
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind(listen)
        .await
        .with_context(|| format!("binding {listen}"))?;
    let bound = listener.local_addr()?;
    *state.remote.lock().unwrap() = Some(Remote::Up {
        listen: listen.to_string(),
        port: bound.port(),
        fingerprint: fingerprint.clone(),
    });
    tracing::info!(%listen, %bound, %fingerprint, "wheeld remote listening");
    let app = crate::server::app(state.clone(), crate::server::Listener::Remote(0));
    let app = limited(app, state).layer(axum::middleware::from_fn(as_socket_addr));
    let tls = TlsListener::new(listener, acceptor)?;
    let next = std::sync::atomic::AtomicU64::new(1);
    tokio::spawn(crate::server::serve_heads_in_time(
        tls,
        app,
        state.links.clone(),
        move |addr| Peer { addr, id: next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) },
        |peer: &Peer| crate::server::Listener::Remote(peer.id),
    ));
    match crate::announce::start(bound, &state.server_name(), &state.server_id) {
        Ok(announcement) => *state.announcement.lock().unwrap() = announcement,
        Err(error) => tracing::warn!(%error, "cannot announce the remote listener with mdns"),
    }
    Ok(bound)
}

/// Withdraw the listener's mdns announcement, before the process ends or re-execs.
pub fn withdraw(state: &AppState) {
    let announcement = state.announcement.lock().unwrap().take();
    drop(announcement);
}

/// Record that `remote.listen` is `listen` and the listener did not start, so `remote_info` says
/// why rather than reporting remote access as off.
pub fn failed(state: &AppState, listen: &str, why: String) {
    *state.remote.lock().unwrap() = Some(Remote::Failed {
        listen: listen.to_string(),
        why,
    });
}

/// The answer to `remote_info`.
pub(crate) fn info(state: &AppState, req: u64) -> wheel_proto::ServerMsg {
    let remote = state.remote.lock().unwrap();
    let (listen, addresses, port, fingerprint, problem) = match remote.as_ref() {
        None => (None, Vec::new(), 0, String::new(), None),
        Some(Remote::Failed { listen, why }) => (
            Some(listen.clone()),
            Vec::new(),
            0,
            String::new(),
            Some(why.clone()),
        ),
        Some(Remote::Up {
            listen,
            port,
            fingerprint,
        }) => {
            let mut addresses = local_addresses();
            addresses.extend(hostname());
            (
                Some(listen.clone()),
                addresses,
                *port,
                fingerprint.clone(),
                None,
            )
        }
    };
    wheel_proto::ServerMsg::Remote {
        req,
        listen,
        addresses,
        port,
        fingerprint,
        problem,
        server: state.server_id.clone(),
        tailnet: state.tailnet.info(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Linux only: binding every interface from a test binary makes macOS ask about the firewall.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_listening_listener_is_found_by_a_browse_until_it_is_withdrawn() {
        use mdns_sd::{ServiceDaemon, ServiceEvent};
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new("/dev/null".into(), "t".into(), dir.path().into(), "/bin/false".into());
        let bound = start(&state, "0.0.0.0:0", dir.path()).await.unwrap();
        let browser = ServiceDaemon::new().unwrap();
        let events = browser.browse(crate::announce::SERVICE_TYPE).unwrap();
        let wait = Duration::from_secs(15);
        let ours = |id: Option<&str>| id == Some(state.server_id());
        let fullname = loop {
            match events.recv_timeout(wait).expect("the listener was not announced") {
                ServiceEvent::ServiceResolved(found) if ours(found.get_property_val_str("id")) => {
                    assert_eq!(found.get_port(), bound.port());
                    assert!(!found.get_addresses().is_empty());
                    break found.get_fullname().to_string();
                }
                _ => {}
            }
        };
        withdraw(&state);
        loop {
            match events.recv_timeout(wait).expect("no goodbye") {
                ServiceEvent::ServiceRemoved(_, gone) if gone == fullname => break,
                _ => {}
            }
        }
        let _ = browser.shutdown();
    }

    #[tokio::test]
    async fn a_remote_connection_asks_after_a_silent_peer() {
        use std::os::fd::AsRawFd as _;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _client = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (tcp, _) = listener.accept().await.unwrap();
        keep_alive(&tcp).unwrap();
        let get = |level, name| {
            let (mut value, mut len) = (0 as libc::c_int, std::mem::size_of::<libc::c_int>() as libc::socklen_t);
            // SAFETY: one c_int option read from a socket this test holds open.
            let got = unsafe { libc::getsockopt(tcp.as_raw_fd(), level, name, (&mut value as *mut libc::c_int).cast(), &mut len) };
            assert_eq!(got, 0, "{}", std::io::Error::last_os_error());
            value
        };
        #[cfg(target_os = "macos")]
        let idle = libc::TCP_KEEPALIVE;
        #[cfg(not(target_os = "macos"))]
        let idle = libc::TCP_KEEPIDLE;
        assert_ne!(get(libc::SOL_SOCKET, libc::SO_KEEPALIVE), 0);
        assert_eq!(get(libc::IPPROTO_TCP, idle), wheel_proto::net::KEEPALIVE_IDLE);
        assert_eq!(get(libc::IPPROTO_TCP, libc::TCP_KEEPINTVL), wheel_proto::net::KEEPALIVE_EVERY);
        assert_eq!(get(libc::IPPROTO_TCP, libc::TCP_KEEPCNT), wheel_proto::net::KEEPALIVE_MISSES);
    }

    #[test]
    fn a_peer_is_blocked_after_five_wrong_tokens_until_the_oldest_ages_out() {
        let throttle = Throttle::default();
        let (peer, other): (IpAddr, IpAddr) =
            ("10.0.0.1".parse().unwrap(), "10.0.0.2".parse().unwrap());
        let start = Instant::now();
        for i in 0..MAX_FAILURES {
            assert!(!throttle.blocked(peer, start), "blocked after {i} failures");
            throttle.failed(peer, start);
        }
        assert!(throttle.blocked(peer, start));
        assert!(!throttle.blocked(other, start));
        assert!(throttle.blocked(peer, start + FAILURE_WINDOW - Duration::from_secs(1)));
        assert!(!throttle.blocked(peer, start + FAILURE_WINDOW));
    }
}
