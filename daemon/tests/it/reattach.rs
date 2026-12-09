//! The terminal contract: each terminal streams on a WebSocket of its own (`GET /term/<id>`) with a
//! replay on every attach, a resume from a byte position, input as binary frames, an exited or
//! closed terminal leaves `status`, one busy terminal holds up no other, and no shell for a client
//! without the token or from a browser.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use wheel_proto::{term_stream_target, ClientMsg, ServerMsg, TermStreamMsg};

use crate::common::{term_attach, term_next, term_read_until, term_replay, term_stream, term_type, TermFrame, TermWs};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;
const TOKEN: &str = "test-token";

async fn start_daemon() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(wheeld::serve(
        listener,
        wheeld::AppState::new(
            "/dev/null".into(),
            TOKEN.into(),
            std::env::temp_dir(),
            env!("CARGO_BIN_EXE_wheeld").into(),
        ),
    ));
    format!("ws://{addr}/ws")
}

async fn connect(base: &str) -> Ws {
    tokio_tungstenite::connect_async(format!("{base}?token={TOKEN}"))
        .await
        .unwrap()
        .0
}

async fn send(ws: &mut Ws, msg: ClientMsg) {
    ws.send(Message::Text(serde_json::to_string(&msg).unwrap().into()))
        .await
        .unwrap();
}

async fn recv(ws: &mut Ws) -> ServerMsg {
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("daemon replied")
            .unwrap()
            .unwrap();
        if let Message::Text(text) = frame {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

async fn open_shell(ws: &mut Ws) -> String {
    send(
        ws,
        ClientMsg::TermOpen {
            req: Some(1),
            cwd: Some("/tmp".into()),
            cols: 100,
            rows: 30,
        },
    )
    .await;
    let ServerMsg::TermOpened {
        id, req: Some(1), ..
    } = recv(ws).await
    else {
        panic!("expected term_opened")
    };
    id
}

/// Type `text` on a terminal's own stream.
async fn input(stream: &mut TermWs, text: &str) {
    stream.send(Message::binary(text.as_bytes().to_vec())).await.unwrap();
}

#[tokio::test]
async fn reattach_replays_output_written_before_the_disconnect() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let id = open_shell(&mut ws).await;
    let mut first = term_attach(&url, TOKEN, &id).await;
    // The marker only appears in output once the shell has run the arithmetic, never in the echoed input.
    input(&mut first, "echo wheel-$((40+2))-marker\r").await;
    term_read_until(&mut first, "wheel-42-marker").await;
    first.close(None).await.unwrap();

    let mut second = term_attach(&url, TOKEN, &id).await;
    let (attached, replay) = term_replay(&mut second).await;
    assert!(matches!(attached, TermStreamMsg::Attached { resumed: false, cols: 100, rows: 30, .. }), "{attached:?}");
    assert!(String::from_utf8_lossy(&replay).contains("wheel-42-marker"), "the daemon kept output for replay");

    send(&mut ws, ClientMsg::Status { req: Some(4) }).await;
    let terms = loop {
        if let ServerMsg::Status { terms, .. } = recv(&mut ws).await {
            break terms;
        }
    };
    assert_eq!(terms.len(), 1);
    assert!(terms[0].alive);
    assert_eq!(terms[0].cwd, "/tmp");
}

/// The position a stream stands at once the output it has read reaches `needle`.
async fn read_to(stream: &mut TermWs, needle: &str) -> wheel_proto::TermPosition {
    let (attached, replay) = term_replay(stream).await;
    let TermStreamMsg::Attached { at, .. } = attached else { unreachable!() };
    let mut at = at;
    let mut seen = replay;
    while !String::from_utf8_lossy(&seen).contains(needle) {
        match term_next(stream).await {
            TermFrame::Bytes(bytes) => {
                at.offset += bytes.len() as u64;
                seen.extend(bytes);
            }
            other => panic!("expected output, got {other:?}"),
        }
    }
    at
}

#[tokio::test]
async fn a_stream_resumed_from_its_position_gets_exactly_the_output_it_missed() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let id = open_shell(&mut ws).await;
    let mut first = term_attach(&url, TOKEN, &id).await;
    input(&mut first, "echo before-$((40+2))\r").await;
    let at = read_to(&mut first, "before-42").await;
    // Whatever the shell prints after the marker (its prompt) is part of what the next stream misses.
    first.close(None).await.unwrap();

    // Output written while no stream was open.
    term_type(&url, TOKEN, &id, b"echo away-$((40+2))\r").await;
    let mut watch = term_attach(&url, TOKEN, &id).await;
    term_read_until(&mut watch, "away-42").await;
    drop(watch);

    let mut second = term_stream(&url, TOKEN, &term_stream_target(&id, Some(&at), false)).await;
    let (attached, missed) = term_replay(&mut second).await;
    let TermStreamMsg::Attached { resumed, at: now, .. } = attached else { unreachable!() };
    assert!(resumed, "the terminal still held the output since {at:?}");
    let missed = String::from_utf8_lossy(&missed).into_owned();
    assert!(missed.contains("away-42"), "{missed:?}");
    assert!(!missed.contains("before-42"), "a resume sends nothing it had sent: {missed:?}");
    assert_eq!(now.epoch, at.epoch);
    assert_eq!(now.offset, at.offset + missed.len() as u64, "the replay is exactly the gap");

    // A position from another screen gets a fresh replay of the whole screen.
    let stale = wheel_proto::TermPosition { epoch: "1".into(), offset: at.offset };
    let mut third = term_stream(&url, TOKEN, &term_stream_target(&id, Some(&stale), false)).await;
    let (attached, replay) = term_replay(&mut third).await;
    assert!(matches!(attached, TermStreamMsg::Attached { resumed: false, .. }), "{attached:?}");
    let replay = String::from_utf8_lossy(&replay);
    assert!(replay.contains("before-42") && replay.contains("away-42"), "{replay:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_flooding_terminal_holds_up_neither_the_control_socket_nor_another_terminal() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let busy = open_shell(&mut ws).await;
    let quiet = open_shell(&mut ws).await;
    // A stream that never reads while its shell writes as fast as it can.
    let mut flood = term_attach(&url, TOKEN, &busy).await;
    input(&mut flood, "yes wheel-flood-line\r").await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    let mut other = term_attach(&url, TOKEN, &quiet).await;
    term_replay(&mut other).await;
    let started = std::time::Instant::now();
    input(&mut other, "echo quiet-$((40+2))\r").await;
    term_read_until(&mut other, "quiet-42").await;
    let echoed = started.elapsed();
    let started = std::time::Instant::now();
    send(&mut ws, ClientMsg::Status { req: Some(8) }).await;
    while !matches!(recv(&mut ws).await, ServerMsg::Status { req: Some(8), .. }) {}
    let answered = started.elapsed();
    // Behind the flood, with the flood's stream never read, neither would arrive at all; the bound
    // only allows for a loaded machine.
    assert!(echoed < Duration::from_secs(10), "the quiet terminal took {echoed:?} beside the flood");
    assert!(answered < Duration::from_secs(10), "status took {answered:?} beside the flood");

    // The flooded stream still works once read: its next frames are output, or an attached that
    // starts it over when it fell too far behind.
    let mut read = 0;
    while read < 1 << 20 {
        match term_next(&mut flood).await {
            TermFrame::Bytes(bytes) => read += bytes.len(),
            TermFrame::Said(TermStreamMsg::Attached { .. }) => {}
            other => panic!("the flooded stream ended: {other:?}"),
        }
    }
    input(&mut flood, "\x03").await;
}

#[tokio::test]
async fn a_long_replay_arrives_as_bounded_frames_that_add_up_to_replay_bytes() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let id = open_shell(&mut ws).await;
    let mut first = term_attach(&url, TOKEN, &id).await;
    input(&mut first, "seq 1 10000 | sed 's/$/ line-of-scrollback-padding/'; echo done-$((40+2))\r").await;
    term_read_until(&mut first, "done-42").await;
    first.close(None).await.unwrap();

    let mut second = term_attach(&url, TOKEN, &id).await;
    let TermFrame::Said(TermStreamMsg::Attached { replay_bytes, .. }) = term_next(&mut second).await else {
        panic!("expected attached")
    };
    assert!(replay_bytes > 128 * 1024, "replay is {replay_bytes} bytes");
    let (mut total, mut frames, mut largest) = (0, 0, 0);
    while total < replay_bytes {
        let TermFrame::Bytes(bytes) = term_next(&mut second).await else { panic!("the replay was cut short") };
        total += bytes.len();
        frames += 1;
        largest = largest.max(bytes.len());
    }
    assert_eq!(total, replay_bytes);
    assert!(frames >= 2, "one frame carried {total} bytes");
    assert!(largest <= 64 * 1024, "largest frame was {largest} bytes");
}

#[tokio::test]
async fn reattach_to_a_full_screen_app_redraws_its_screen_over_the_shell_screen() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let id = open_shell(&mut ws).await;
    let mut first = term_attach(&url, TOKEN, &id).await;
    // Like vim: shell output, then the alternate screen, cleared, with text drawn at row 3; the
    // sleep keeps the shell from drawing a prompt over it.
    input(
        &mut first,
        "echo before-$((1+1)); printf '\\033[?1049h\\033[2J\\033[3;5Hfull-%s' $((40+2)); sleep 5\r",
    )
    .await;
    term_read_until(&mut first, "full-42").await;
    first.close(None).await.unwrap();

    let mut second = term_attach(&url, TOKEN, &id).await;
    let replay = String::from_utf8_lossy(&term_replay(&mut second).await.1).into_owned();
    // The shell's screen first, then the switch to the alternate screen, then what the app drew,
    // so the shell's output is there again when the app exits.
    let at = |text: &str| replay.find(text).unwrap_or_else(|| panic!("no {text:?}: {replay:?}"));
    assert!(at("before-2") < at("\x1b[?1049h"), "{replay:?}");
    assert!(at("\x1b[?1049h") < at("full-42"), "{replay:?}");
    // The cursor is where the app left it, placed last: row 3, after `full-42` at column 5.
    let cursor = replay.rfind("\x1b[3;12H").unwrap_or_else(|| panic!("{replay:?}"));
    assert!(at("full-42") < cursor, "{replay:?}");
    assert!(!replay[cursor + "\x1b[3;12H".len()..].contains('H'), "{replay:?}");
}

/// The terminals `status` lists, by id.
async fn listed(ws: &mut Ws) -> Vec<String> {
    send(ws, ClientMsg::Status { req: Some(90) }).await;
    loop {
        if let ServerMsg::Status { terms, .. } = recv(ws).await {
            return terms.into_iter().map(|t| t.id).collect();
        }
    }
}

/// The reply to the request numbered `req`.
async fn reply(ws: &mut Ws, req: u64) -> ServerMsg {
    loop {
        match recv(ws).await {
            ServerMsg::Ok { req: r } if r == req => return ServerMsg::Ok { req: r },
            reply @ ServerMsg::Error { req: Some(r), .. } if r == req => return reply,
            _ => {}
        }
    }
}

/// Read a stream to its `exited`, which wheeld follows by closing it.
async fn exit_code(stream: &mut TermWs) -> Option<u32> {
    loop {
        match term_next(stream).await {
            TermFrame::Said(TermStreamMsg::Exited { code }) => {
                assert!(matches!(term_next(stream).await, TermFrame::Closed), "wheeld closes the stream after exited");
                return code;
            }
            TermFrame::Closed => panic!("the stream closed with no exited"),
            _ => {}
        }
    }
}

/// The HTTP status wheeld answers an upgrade to `target` with.
async fn refused_with(url: &str, target: &str) -> u16 {
    let base = url.split('?').next().unwrap();
    let url = wheel_proto::sibling_socket(&format!("{base}?token={TOKEN}"), target).unwrap();
    match tokio_tungstenite::connect_async(url).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => response.status().as_u16(),
        other => panic!("expected a refusal, got {:?}", other.map(|_| ())),
    }
}

/// Wait for `status` to stop listing every terminal.
async fn until_none_listed(ws: &mut Ws, id: &str) {
    let mut left = listed(ws).await;
    for _ in 0..2400 {
        if left.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
        left = listed(ws).await;
    }
    assert_eq!(left, Vec::<String>::new(), "status still lists {id}");
}

#[tokio::test]
async fn an_exited_terminal_is_dropped_once_its_exit_is_delivered() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let id = open_shell(&mut ws).await;
    let mut stream = term_attach(&url, TOKEN, &id).await;
    input(&mut stream, "exit 7\r").await;
    assert_eq!(exit_code(&mut stream).await, Some(7));
    // The exit reaches the stream before the daemon forgets the terminal, so wait briefly.
    until_none_listed(&mut ws, &id).await;
    assert_eq!(refused_with(&url, &term_stream_target(&id, None, false)).await, 404);
}

#[tokio::test]
async fn an_exit_nobody_saw_waits_for_the_next_attach() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let id = open_shell(&mut ws).await;
    term_type(&url, TOKEN, &id, b"exit 7\r").await;
    let mut alive = true;
    for _ in 0..1200 {
        send(&mut ws, ClientMsg::Status { req: None }).await;
        if let ServerMsg::Status { terms, .. } = recv(&mut ws).await {
            assert_eq!(terms.len(), 1, "an undelivered exit keeps the terminal listed");
            alive = terms[0].alive;
            if !alive {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!alive, "the shell exited");

    let mut stream = term_attach(&url, TOKEN, &id).await;
    assert_eq!(exit_code(&mut stream).await, Some(7));
    until_none_listed(&mut ws, &id).await;
}

#[tokio::test]
async fn term_close_ends_a_terminal_and_status_stops_listing_it() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let id = open_shell(&mut ws).await;
    let other = open_shell(&mut ws).await;
    let mut both = vec![id.clone(), other.clone()];
    both.sort();
    assert_eq!(listed(&mut ws).await, both);

    send(&mut ws, ClientMsg::TermClose { req: Some(5), id: id.clone() }).await;
    assert!(matches!(reply(&mut ws, 5).await, ServerMsg::Ok { req: 5 }));
    assert_eq!(listed(&mut ws).await, vec![other.clone()]);

    send(&mut ws, ClientMsg::TermClose { req: Some(6), id: id.clone() }).await;
    let ServerMsg::Error { message, .. } = reply(&mut ws, 6).await else {
        panic!("closing twice is an error")
    };
    assert_eq!(message, format!("no terminal {id}"));
}

#[tokio::test]
async fn each_stream_of_a_terminal_gets_its_output_once() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let id = open_shell(&mut ws).await;
    let mut one = term_attach(&url, TOKEN, &id).await;
    let mut two = term_attach(&url, TOKEN, &id).await;
    term_replay(&mut one).await;
    term_replay(&mut two).await;
    input(&mut one, "echo once-$((6*7))-done\r").await;
    for stream in [&mut one, &mut two] {
        let mut seen = term_read_until(stream, "once-42-done").await;
        // Wait for a duplicate to arrive too, then count.
        while let Ok(TermFrame::Bytes(bytes)) = tokio::time::timeout(Duration::from_millis(200), term_next(stream)).await {
            seen.push_str(&String::from_utf8_lossy(&bytes));
        }
        assert_eq!(seen.matches("once-42-done").count(), 1, "output arrived once: {seen:?}");
    }
}

#[tokio::test]
async fn refuses_clients_without_the_token_or_from_a_browser() {
    let url = start_daemon().await;
    assert!(
        tokio_tungstenite::connect_async(&url).await.is_err(),
        "no token"
    );
    assert!(
        tokio_tungstenite::connect_async(format!("{url}?token=wrong"))
            .await
            .is_err(),
        "wrong token"
    );
    let mut req = format!("{url}?token={TOKEN}")
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("origin", "https://example.com".parse().unwrap());
    assert!(
        tokio_tungstenite::connect_async(req).await.is_err(),
        "browser origin"
    );
}

#[tokio::test]
async fn a_terminal_stream_is_refused_without_the_token_from_a_browser_or_for_no_terminal() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    let id = open_shell(&mut ws).await;
    let base = url.trim_end_matches("/ws");
    let refused = |result: Result<_, tokio_tungstenite::tungstenite::Error>| match result {
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => response.status().as_u16(),
        other => panic!("expected a refusal, got {:?}", other.map(|_: (Ws, _)| ())),
    };
    assert_eq!(refused(tokio_tungstenite::connect_async(format!("{base}/term/{id}")).await), 401);
    assert_eq!(refused(tokio_tungstenite::connect_async(format!("{base}/term/{id}?token=wrong")).await), 401);
    let mut req = format!("{base}/term/{id}?token={TOKEN}").into_client_request().unwrap();
    req.headers_mut().insert("origin", "https://example.com".parse().unwrap());
    assert_eq!(refused(tokio_tungstenite::connect_async(req).await), 403);
    assert_eq!(refused_with(&url, "/term/t-missing").await, 404);
}

#[tokio::test]
async fn an_error_from_a_terminal_op_names_the_terminal() {
    let url = start_daemon().await;
    let mut ws = connect(&url).await;
    send(&mut ws, ClientMsg::TermResize { req: None, id: "t-missing".into(), cols: 80, rows: 24 }).await;
    assert_eq!(
        recv(&mut ws).await,
        ServerMsg::Error {
            req: None,
            term: Some("t-missing".into()),
            message: "no terminal t-missing".into(),
        }
    );
}
