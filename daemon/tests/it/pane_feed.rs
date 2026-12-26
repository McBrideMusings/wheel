//! A pane's feed (`/feed/<pane>`), with a scripted client standing in for the Mac app: it is asked
//! for pictures only while someone watches, its labels reach the watcher, input reaches it, and an
//! agent's pane takes none.

use crate::common;

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use wheel_proto::{ClientMsg, ServerMsg};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;
const TOKEN: &str = "pane-feed-test-token";
const JPEG: &[u8] = b"\xff\xd8not really a picture";

async fn send(ws: &mut Ws, msg: ClientMsg) {
    ws.send(Message::Text(serde_json::to_string(&msg).unwrap().into())).await.unwrap();
}

async fn recv(ws: &mut Ws) -> ServerMsg {
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .expect("daemon replied")
            .unwrap()
            .unwrap();
        if let Message::Text(text) = frame {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

/// One HTTP request whose response is read as it streams.
async fn request(addr: &str, method: &str, path: &str, body: &str) -> TcpStream {
    let mut tcp = TcpStream::connect(addr).await.unwrap();
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    tcp.write_all(head.as_bytes()).await.unwrap();
    tcp
}

/// Read until `end` has arrived; everything read so far.
async fn read_until(tcp: &mut TcpStream, seen: &mut String, end: &str) {
    let mut buf = [0u8; 4096];
    while !seen.contains(end) {
        let n = tokio::time::timeout(Duration::from_secs(30), tcp.read(&mut buf))
            .await
            .unwrap_or_else(|_| panic!("no {end:?} in {seen:?}"))
            .unwrap();
        assert!(n > 0, "closed before {end:?}: {seen:?}");
        seen.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
}

async fn status(tcp: &mut TcpStream) -> String {
    let mut seen = String::new();
    read_until(tcp, &mut seen, "\r\n").await;
    seen.lines().next().unwrap().to_string()
}

#[tokio::test]
async fn a_watched_pane_is_pictured_by_its_client_and_takes_input() {
    let dir = std::env::temp_dir().join(format!("wheel-feed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let state = wheeld::AppState::new("/dev/null".into(), TOKEN.into(), dir.clone(), env!("CARGO_BIN_EXE_wheeld").into());
    let serving = tokio::spawn(wheeld::serve(listener, state.clone()));
    let _daemon = common::Daemon::new(serving, state);
    let url = format!("ws://{addr}/ws?token={TOKEN}");

    let mut app = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let create = ClientMsg::SpaceCreate { req: Some(1), cwd: None, name: None, focus: false, pane: None, session: None };
    send(&mut app, create).await;
    let space = loop {
        if let ServerMsg::Created { req: 1, id, .. } = recv(&mut app).await {
            break id;
        }
    };
    send(&mut app, ClientMsg::Status { req: Some(3) }).await;
    let spaces = loop {
        if let ServerMsg::Status { req: Some(3), spaces, .. } = recv(&mut app).await {
            break spaces;
        }
    };
    let pane = wheeld::spaces::first_pane(&spaces.iter().find(|s| s.id == space).unwrap().root).to_string();

    // Nobody can send it yet.
    let mut early = request(&addr, "GET", &format!("/feed/{pane}/feed"), "").await;
    let refused = status(&mut early).await;
    assert!(refused.contains("409"), "{refused}");
    send(&mut app, ClientMsg::FeedOffer {}).await;
    send(&mut app, ClientMsg::Status { req: Some(2) }).await;
    while !matches!(recv(&mut app).await, ServerMsg::Status { .. }) {}
    let mut unwatched = request(&addr, "POST", &format!("/feed/{pane}/input"), r#"[{"type":"move","x":1,"y":2}]"#).await;
    assert!(status(&mut unwatched).await.contains("409"));

    let mut watcher = request(&addr, "GET", &format!("/feed/{pane}/feed"), "").await;
    let (id, asked) = loop {
        if let ServerMsg::FeedStart { id, pane } = recv(&mut app).await {
            break (id, pane);
        }
    };
    assert_eq!(asked, pane);
    let put = format!("/feed-picture/{id}?time=42&pointer=10,20&keys=Space");
    assert_eq!(common::put(&url, TOKEN, &put, JPEG).await.0, 204);
    let mut seen = String::new();
    read_until(&mut watcher, &mut seen, "not really a picture").await;
    for line in ["200 OK", "multipart/x-mixed-replace; boundary=wheel-feed", "X-Time-Ms: 42", "X-Pointer: 10,20", "X-Keys: Space"] {
        assert!(seen.contains(line), "{line} missing from {seen}");
    }
    // A label that would break out of its header line is refused.
    let forged = format!("/feed-picture/{id}?keys=a%0d%0aContent-Length:%200");
    assert_eq!(common::put(&url, TOKEN, &forged, JPEG).await.0, 400);

    let mut click = request(&addr, "POST", &format!("/feed/{pane}/input"), r#"[{"type":"click","x":3,"y":0,"button":"left"}]"#).await;
    let (input, events) = loop {
        if let ServerMsg::FeedInput { id: of, input, events } = recv(&mut app).await {
            assert_eq!(of, id);
            break (input, events);
        }
    };
    assert_eq!((events[0].kind.as_str(), events[0].x, events[0].y), ("click", 3.0, 0.0));
    send(&mut app, ClientMsg::FeedInputDone { id, input, error: None }).await;
    assert!(status(&mut click).await.contains("204"));

    // A terminal's keys are written by wheeld: the app is not asked.
    let kind = wheel_proto::NewPaneKind::Terminal;
    let set = ClientMsg::PaneSetKind { req: Some(5), pane: pane.clone(), kind, files: None, home: None, artifact: None, scope: None, url: None, plugin: None };
    send(&mut app, set).await;
    send(&mut app, ClientMsg::Status { req: Some(6) }).await;
    while !matches!(recv(&mut app).await, ServerMsg::Status { req: Some(6), .. }) {}
    let mut typed = request(&addr, "POST", &format!("/feed/{pane}/input"), r#"[{"type":"key","key":"a"}]"#).await;
    assert!(status(&mut typed).await.contains("204"));
    let mut clicked = request(&addr, "POST", &format!("/feed/{pane}/input"), r#"[{"type":"click","x":1,"y":1}]"#).await;
    assert!(status(&mut clicked).await.contains("409"));
    let mut window = request(&addr, "POST", "/feed/app/input", r#"[{"type":"key","key":"a"}]"#).await;
    assert!(status(&mut window).await.contains("403"));

    // The person stops it: the stream ends, and the client's next picture is told so.
    send(&mut app, ClientMsg::FeedEnded { id, message: "stopped".into() }).await;
    read_until(&mut watcher, &mut seen, "--wheel-feed--").await;
    assert_eq!(common::put(&url, TOKEN, &put, JPEG).await.0, 410);

    // The last watcher leaving stops the client.
    let watcher = request(&addr, "GET", &format!("/feed/{pane}/feed"), "").await;
    let id = loop {
        if let ServerMsg::FeedStart { id, .. } = recv(&mut app).await {
            break id;
        }
    };
    assert_eq!(common::put(&url, TOKEN, &format!("/feed-picture/{id}"), JPEG).await.0, 204);
    drop(watcher);
    // The server notices the closed connection when it next writes to it.
    let mut stopped = false;
    for _ in 0..50 {
        let _ = common::put(&url, TOKEN, &format!("/feed-picture/{id}"), JPEG).await;
        if let Ok(ServerMsg::FeedStop { id: of }) = tokio::time::timeout(Duration::from_millis(200), recv(&mut app)).await {
            assert_eq!(of, id);
            stopped = true;
            break;
        }
    }
    assert!(stopped, "no feed_stop");
}

#[tokio::test]
async fn the_mac_and_the_iphone_each_send_their_own_copy() {
    let dir = std::env::temp_dir().join(format!("wheel-feed-phone-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let state = wheeld::AppState::new("/dev/null".into(), TOKEN.into(), dir.clone(), env!("CARGO_BIN_EXE_wheeld").into());
    let serving = tokio::spawn(wheeld::serve(listener, state.clone()));
    let _daemon = common::Daemon::new(serving, state);
    let url = format!("ws://{addr}/ws?token={TOKEN}");

    let mut mac = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let mut phone = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let create = ClientMsg::SpaceCreate { req: Some(1), cwd: None, name: None, focus: false, pane: None, session: None };
    send(&mut mac, create).await;
    let space = loop {
        if let ServerMsg::Created { req: 1, id, .. } = recv(&mut mac).await {
            break id;
        }
    };
    send(&mut mac, ClientMsg::Status { req: Some(3) }).await;
    let spaces = loop {
        if let ServerMsg::Status { req: Some(3), spaces, .. } = recv(&mut mac).await {
            break spaces;
        }
    };
    let pane = wheeld::spaces::first_pane(&spaces.iter().find(|s| s.id == space).unwrap().root).to_string();

    // A phone that offers is no Mac.
    send(&mut phone, ClientMsg::FeedOfferPhone {}).await;
    send(&mut phone, ClientMsg::Status { req: Some(2) }).await;
    while !matches!(recv(&mut phone).await, ServerMsg::Status { .. }) {}
    let mut no_mac = request(&addr, "GET", &format!("/feed/{pane}/feed"), "").await;
    assert!(status(&mut no_mac).await.contains("409"));

    send(&mut mac, ClientMsg::FeedOffer {}).await;
    send(&mut mac, ClientMsg::Status { req: Some(4) }).await;
    while !matches!(recv(&mut mac).await, ServerMsg::Status { req: Some(4), .. }) {}

    // Both watched at once, each fed by its own client.
    let mut on_phone = request(&addr, "GET", &format!("/feed/{pane}/phone/feed"), "").await;
    let phone_id = loop {
        if let ServerMsg::FeedStart { id, .. } = recv(&mut phone).await {
            break id;
        }
    };
    let mut on_mac = request(&addr, "GET", &format!("/feed/{pane}/feed"), "").await;
    let mac_id = loop {
        if let ServerMsg::FeedStart { id, .. } = recv(&mut mac).await {
            break id;
        }
    };
    assert_ne!(phone_id, mac_id);
    let phone_picture: &[u8] = b"\xff\xd8the phone's";
    let mac_picture: &[u8] = b"\xff\xd8the mac's";
    assert_eq!(common::put(&url, TOKEN, &format!("/feed-picture/{phone_id}?time=1"), phone_picture).await.0, 204);
    assert_eq!(common::put(&url, TOKEN, &format!("/feed-picture/{mac_id}?time=2"), mac_picture).await.0, 204);
    let (mut seen_phone, mut seen_mac) = (String::new(), String::new());
    read_until(&mut on_phone, &mut seen_phone, "the phone's").await;
    read_until(&mut on_mac, &mut seen_mac, "the mac's").await;
    assert!(!seen_phone.contains("the mac's") && !seen_mac.contains("the phone's"));

    // The iPhone is watched only, and the whole window is the Mac's.
    let mut input = request(&addr, "POST", &format!("/feed/{pane}/phone/input"), r#"[{"type":"click","x":1,"y":1}]"#).await;
    assert!(status(&mut input).await.contains("403"));
    let mut app = request(&addr, "GET", "/feed/app/phone/feed", "").await;
    assert!(status(&mut app).await.contains("404"));

    drop(on_phone);
    loop {
        if let ServerMsg::FeedStop { id } = recv(&mut phone).await {
            assert_eq!(id, phone_id);
            break;
        }
    }
}
