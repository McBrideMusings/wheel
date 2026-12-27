//! One terminal's own WebSocket to wheeld (`GET /term/<id>`, [`wheel_proto::term_stream_target`]):
//! a thread that reads its output as binary frames, writes what is typed as binary frames, and
//! when the socket drops dials again from the last byte it read, so wheeld resends only what was
//! missed. A busy terminal fills only its own socket: the control connection and every other
//! terminal go on unaffected.
use crate::daemon::{Endpoint, Socket};
use futures::channel::mpsc as fmpsc;
use std::os::fd::AsRawFd as _;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::Duration;
use tungstenite::Message;
use wheel_proto::{TermPosition, TermStreamMsg};

/// What a terminal's stream reported, for the model drawing it.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    Said(TermStreamMsg),
    Bytes(Vec<u8>),
}

/// Where a window's term streams report: each event with its term's id and the stream it came
/// from ([`next_stream`]), so a model drops what a stream it has replaced still had queued.
pub type Events = fmpsc::UnboundedSender<(String, u64, StreamEvent)>;

/// A number no other stream of this process has had.
pub fn next_stream() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Pause between attempts to dial again: doubles from the first to the last, then stays.
const BACKOFF: [Duration; 4] = [Duration::from_millis(250), Duration::from_millis(500), Duration::from_secs(1), Duration::from_secs(2)];

/// The stream of one terminal, open until dropped or until the shell ends.
pub struct TermStream {
    input: mpsc::Sender<Vec<u8>>,
    wake: UnixStream,
}

impl std::fmt::Debug for TermStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TermStream")
    }
}

impl TermStream {
    /// Stream term `id` from `endpoint`'s wheeld, resuming at `from` when given; each event goes to
    /// `events` with the term's id and `stream`.
    pub fn open(endpoint: &Endpoint, id: &str, stream: u64, from: Option<TermPosition>, events: Events) -> TermStream {
        let (input, typed) = mpsc::channel();
        let (wake, woken) = UnixStream::pair().expect("a socket pair for a terminal stream's wake-ups");
        wake.set_nonblocking(true).expect("a non-blocking wake socket");
        woken.set_nonblocking(true).expect("a non-blocking wake socket");
        let (endpoint, id) = (endpoint.clone(), id.to_owned());
        std::thread::Builder::new()
            .name(format!("term {id}"))
            .spawn(move || run(&endpoint, &id, stream, from, &events, &typed, &woken))
            .expect("a thread for a terminal stream");
        TermStream { input, wake }
    }

    /// Type `bytes` into the term. Dropped while the stream is down, as a keystroke into a
    /// terminal that is not there.
    pub fn send(&self, bytes: Vec<u8>) {
        if self.input.send(bytes).is_ok() {
            let _ = std::io::Write::write(&mut &self.wake, &[1]);
        }
    }
}

impl Drop for TermStream {
    fn drop(&mut self) {
        // The thread sees its input channel closed at its next wake-up and ends.
        let _ = std::io::Write::write(&mut &self.wake, &[0]);
    }
}

/// Why one socket's session ended.
enum Ended {
    /// The model dropped the stream, the window's events have no reader, or the shell ended.
    Done,
    /// The socket closed or never opened; dial again from the last byte read.
    Lost(String),
}

fn run(endpoint: &Endpoint, id: &str, stream: u64, mut from: Option<TermPosition>, events: &Events, typed: &mpsc::Receiver<Vec<u8>>, woken: &UnixStream) {
    let mut failures: usize = 0;
    loop {
        let opened = std::time::Instant::now();
        match session(endpoint, id, stream, &mut from, events, typed, woken) {
            Ended::Done => return,
            Ended::Lost(why) => {
                // A session that ran a while had the network; the next attempt starts quickly.
                failures = if opened.elapsed() > Duration::from_secs(5) { 0 } else { failures + 1 };
                eprintln!("wheel-gpui: term {id}: stream lost ({why}); dialling again");
            }
        }
        // Sleep the backoff, waking early only to end when the model let go.
        let pause = BACKOFF[failures.saturating_sub(1).min(BACKOFF.len() - 1)];
        let mut fds = [libc::pollfd { fd: woken.as_raw_fd(), events: libc::POLLIN, revents: 0 }];
        // SAFETY: one pollfd owned by this frame, for a descriptor this thread keeps open.
        unsafe { libc::poll(fds.as_mut_ptr(), 1, pause.as_millis() as i32) };
        if drain(woken, typed).is_err() {
            return;
        }
    }
}

/// Empty the wake socket and drop input typed while no socket was up; Err when the model let go.
fn drain(woken: &UnixStream, typed: &mpsc::Receiver<Vec<u8>>) -> Result<(), ()> {
    let mut buf = [0u8; 64];
    while matches!(std::io::Read::read(&mut &*woken, &mut buf), Ok(n) if n > 0) {}
    loop {
        match typed.try_recv() {
            Ok(_) => {}
            Err(mpsc::TryRecvError::Empty) => return Ok(()),
            Err(mpsc::TryRecvError::Disconnected) => return Err(()),
        }
    }
}

fn session(endpoint: &Endpoint, id: &str, number: u64, from: &mut Option<TermPosition>, events: &Events, typed: &mpsc::Receiver<Vec<u8>>, woken: &UnixStream) -> Ended {
    let target = wheel_proto::term_stream_target(id, from.as_ref(), false);
    let Some(url) = wheel_proto::sibling_socket(&endpoint.ws, &target) else { return Ended::Lost(format!("{} names no host", endpoint.url())) };
    let mut ws: Socket = match crate::daemon::socket(&url, endpoint.pin()) {
        Ok(ws) => ws,
        // The terminal is gone (ended, or closed by another client): nothing to dial again for.
        Err(error) if error.downcast_ref::<crate::daemon::Refused>().is_some_and(|r| r.status == 404) => {
            eprintln!("wheel-gpui: term {id}: {error:#}; its stream ends");
            return Ended::Done;
        }
        Err(error) => return Ended::Lost(format!("{error:#}")),
    };
    let Some(stream) = crate::daemon::tcp(&ws) else { return Ended::Lost("not a socket".into()) };
    if let Err(error) = stream.set_nonblocking(true) {
        return Ended::Lost(error.to_string());
    }
    let socket_fd = stream.as_raw_fd();
    // Input typed while the socket was down is not sent late into whatever runs now.
    if drain(woken, typed).is_err() {
        return Ended::Done;
    }
    let tell = |event| {
        events.unbounded_send((id.to_owned(), number, event)).map_err(|_| {
            eprintln!("wheel-gpui: term {id}: stream {number} ends, the window reads no events");
            Ended::Done
        })
    };
    let mut unsent;
    // Bytes of the current replay still to come, and where the output stands once they are in.
    // `from` moves there only when the whole replay has been read: a stream cut off inside it
    // resumes from before it (a resumed replay) or asks for a fresh one (a fresh replay).
    let mut replay_left = 0u64;
    let mut after_replay: Option<TermPosition> = None;
    // Each turn reads before it waits: what came in with the handshake's reply is already inside
    // tungstenite, where a poll of the socket does not see it.
    loop {
        loop {
            match typed.try_recv() {
                // A frame the socket cannot take at once waits in tungstenite's buffer for the flush below.
                Ok(bytes) => match ws.write(Message::binary(bytes)) {
                    Ok(()) => {}
                    Err(e) if would_block(&e) => {}
                    Err(e) => return Ended::Lost(e.to_string()),
                },
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    let _ = ws.close(None);
                    let _ = ws.flush();
                    return Ended::Done;
                }
            }
        }
        match ws.flush() {
            Ok(()) => unsent = false,
            Err(e) if would_block(&e) => unsent = true,
            Err(e) => return Ended::Lost(e.to_string()),
        }
        // Every frame that has arrived, those tungstenite already holds included.
        loop {
            match ws.read() {
                Ok(Message::Binary(bytes)) => {
                    let replayed = replay_left.min(bytes.len() as u64);
                    replay_left -= replayed;
                    if replay_left == 0 && let Some(at) = after_replay.take() {
                        *from = Some(at);
                    }
                    if replay_left == 0 && let Some(at) = from.as_mut() {
                        at.offset += bytes.len() as u64 - replayed;
                    }
                    if let Err(done) = tell(StreamEvent::Bytes(bytes.to_vec())) {
                        return done;
                    }
                }
                Ok(Message::Text(text)) => {
                    let Ok(said) = serde_json::from_str::<TermStreamMsg>(&text) else { continue };
                    let exited = matches!(said, TermStreamMsg::Exited { .. });
                    if let TermStreamMsg::Attached { at, replay_bytes, resumed, .. } = &said {
                        if !*resumed {
                            *from = None;
                        }
                        replay_left = *replay_bytes as u64;
                        if replay_left == 0 {
                            *from = Some(at.clone());
                        } else {
                            after_replay = Some(at.clone());
                        }
                    }
                    if let Err(done) = tell(StreamEvent::Said(said)) {
                        return done;
                    }
                    if exited {
                        return Ended::Done;
                    }
                }
                Ok(Message::Close(_)) => return Ended::Lost("wheeld closed the stream".into()),
                Ok(_) => {}
                Err(e) if would_block(&e) => break,
                Err(e) => return Ended::Lost(e.to_string()),
            }
        }
        let mut fds = [
            libc::pollfd { fd: socket_fd, events: libc::POLLIN | if unsent { libc::POLLOUT } else { 0 }, revents: 0 },
            libc::pollfd { fd: woken.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        // SAFETY: two pollfds owned by this frame, for descriptors this session keeps open.
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return Ended::Lost(format!("waiting on the socket: {}", std::io::Error::last_os_error()));
        }
        let mut buf = [0u8; 64];
        while matches!(std::io::Read::read(&mut &*woken, &mut buf), Ok(n) if n > 0) {}
    }
}

fn would_block(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(io) if io.kind() == std::io::ErrorKind::WouldBlock)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};

    /// wheeld's replay can reach the client in the same read as the reply that opens the socket,
    /// so it is already inside tungstenite and the socket has nothing left to poll.
    #[test]
    fn a_replay_that_arrives_with_the_handshake_is_read() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = vec![];
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let request = String::from_utf8(request).unwrap();
            let key = request.lines().find_map(|l| l.split_once(": ").filter(|(name, _)| name.eq_ignore_ascii_case("sec-websocket-key"))).unwrap().1;
            let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
            let mut reply = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").into_bytes();
            // One unmasked binary frame, sent in the same write as the reply.
            reply.extend_from_slice(&[0x82, 2, b'h', b'i']);
            socket.write_all(&reply).unwrap();
            // Say nothing more and keep the socket open until the client goes.
            let _ = socket.read(&mut [0]);
        });
        let token = std::env::temp_dir().join(format!("wheel-term-stream-token-{}", std::process::id()));
        std::fs::write(&token, "t").unwrap();
        let endpoint = Endpoint::new(&format!("ws://127.0.0.1:{port}/ws"), &token).unwrap();
        let (events, mut said) = fmpsc::unbounded();
        let stream = TermStream::open(&endpoint, "t1", 7, None, events);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let got = loop {
            match said.try_recv() {
                Ok(got) => break Some(got),
                Err(_) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
                Err(_) => break None,
            }
        };
        drop(stream);
        server.join().unwrap();
        let _ = std::fs::remove_file(token);
        assert_eq!(got, Some(("t1".to_owned(), 7, StreamEvent::Bytes(b"hi".to_vec()))));
    }
}
