//! `pane_shot` over the socket, with scripted clients standing in for the Mac app: the daemon asks
//! the newest client that offered to render, falls through to the next when one does not show the
//! pane, writes the image whole, and says which of its failures it hit.

use crate::common;

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use wheel_proto::{ClientMsg, ServerMsg};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;
const TOKEN: &str = "pane-shot-test-token";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot really an image, but it starts like one";

async fn start(dir: &std::path::Path) -> (String, common::Daemon) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = wheeld::AppState::new(
        "/dev/null".into(),
        TOKEN.into(),
        dir.to_path_buf(),
        env!("CARGO_BIN_EXE_wheeld").into(),
    );
    let serving = tokio::spawn(wheeld::serve(listener, state.clone()));
    (
        format!("ws://{addr}/ws?token={TOKEN}"),
        common::Daemon::new(serving, state),
    )
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("wheel-shot-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Answer render `id` as a client does, the PNG's bytes in `PUT /render/<id>`: wheeld's status.
async fn answer(url: &str, id: u64, png: &[u8]) -> u16 {
    common::put(url, TOKEN, &wheel_proto::render_target(id, None), png).await.0
}

async fn connect(url: &str) -> Ws {
    tokio_tungstenite::connect_async(url).await.unwrap().0
}

async fn send(ws: &mut Ws, msg: ClientMsg) {
    ws.send(Message::Text(serde_json::to_string(&msg).unwrap().into()))
        .await
        .unwrap();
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

/// A client that offered to render and has been heard by the daemon.
async fn renderer(url: &str) -> Ws {
    let mut ws = connect(url).await;
    send(&mut ws, ClientMsg::RenderOffer { kind: wheel_proto::ClientKind::Mac }).await;
    // A request that comes back proves the offer was read before the next client's.
    send(&mut ws, ClientMsg::Status { req: Some(1) }).await;
    loop {
        if matches!(recv(&mut ws).await, ServerMsg::Status { .. }) {
            return ws;
        }
    }
}

async fn shot(ws: &mut Ws, pane: &str, path: &str) {
    send(
        ws,
        ClientMsg::PaneShot {
            req: Some(7),
            pane: pane.into(),
            path: path.into(),
            on: None,
            full: false,
        },
    )
    .await;
}

/// The reply to `pane_shot`: the byte count, or the daemon's error.
async fn shot_reply(ws: &mut Ws) -> Result<u64, String> {
    loop {
        match recv(ws).await {
            ServerMsg::PaneShot { req: 7, bytes, .. } => return Ok(bytes),
            ServerMsg::Error {
                req: Some(7),
                message,
                ..
            } => return Err(message),
            _ => {}
        }
    }
}

/// The next `render_pane` request this client is sent.
async fn render_request(ws: &mut Ws) -> (u64, String) {
    loop {
        if let ServerMsg::RenderPane { id, pane, .. } = recv(ws).await {
            return (id, pane);
        }
    }
}

#[tokio::test]
async fn a_shot_asks_the_newest_renderer_and_writes_the_file_whole() {
    let dir = scratch("ok");
    let (url, daemon) = start(&dir).await;
    let mut cli = connect(&url).await;
    let out = dir.join("pane.png");
    let out_text = out.to_str().unwrap();

    // Nobody renders: the error says so, and nothing is written.
    shot(&mut cli, "p1", out_text).await;
    let message = shot_reply(&mut cli).await.unwrap_err();
    assert!(message.contains("no client is connected"), "{message}");
    assert!(!out.exists());

    // A relative path is refused before any client is asked.
    shot(&mut cli, "p1", "pane.png").await;
    let message = shot_reply(&mut cli).await.unwrap_err();
    assert!(message.contains("not an absolute path"), "{message}");

    // Two renderers: the newer is asked first, says it does not show the pane, and the older one
    // is asked next and answers.
    let mut older = renderer(&url).await;
    let mut newer = renderer(&url).await;
    shot(&mut cli, "p1", out_text).await;
    let (id, pane) = render_request(&mut newer).await;
    assert_eq!(pane, "p1");
    send(
        &mut newer,
        ClientMsg::RenderRefused {
            id,
            message: "not shown".into(),
        },
    )
    .await;
    let (id, pane) = render_request(&mut older).await;
    assert_eq!(pane, "p1");
    assert_eq!(
        common::put(&url, "not the token", &wheel_proto::render_target(id, None), PNG).await.0,
        401,
        "bytes without the token answer nothing"
    );
    assert_eq!(answer(&url, id, PNG).await, 204);
    assert_eq!(shot_reply(&mut cli).await, Ok(PNG.len() as u64));
    assert_eq!(std::fs::read(&out).unwrap(), PNG);
    assert_eq!(answer(&url, id, PNG).await, 404, "a render answered once takes no second answer");

    // Every client refusing as "not shown" is one message naming the pane; any other refusal is
    // passed on.
    shot(&mut cli, "p999", out_text).await;
    let (id, _) = render_request(&mut newer).await;
    send(
        &mut newer,
        ClientMsg::RenderRefused {
            id,
            message: "not shown".into(),
        },
    )
    .await;
    let (id, _) = render_request(&mut older).await;
    send(
        &mut older,
        ClientMsg::RenderRefused {
            id,
            message: "not shown".into(),
        },
    )
    .await;
    assert_eq!(
        shot_reply(&mut cli).await,
        Err("no connected client shows pane p999".into())
    );
    shot(&mut cli, "p1", out_text).await;
    let (id, _) = render_request(&mut newer).await;
    send(
        &mut newer,
        ClientMsg::RenderRefused {
            id,
            message: "the view has no size".into(),
        },
    )
    .await;
    drop(older);
    let message = shot_reply(&mut cli).await.unwrap_err();
    assert!(message.contains("the view has no size"), "{message}");

    // A client that sends something that is not a PNG writes nothing new.
    let before = std::fs::read(&out).unwrap();
    shot(&mut cli, "p1", out_text).await;
    let (id, _) = render_request(&mut newer).await;
    assert_eq!(answer(&url, id, b"GIF89a").await, 204);
    let message = shot_reply(&mut cli).await.unwrap_err();
    assert!(message.contains("not a PNG"), "{message}");
    assert_eq!(std::fs::read(&out).unwrap(), before);

    daemon.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

/// The reply to request `req`, skipping every other frame.
async fn reply(ws: &mut Ws, req: u64) -> ServerMsg {
    loop {
        let msg = recv(ws).await;
        if msg.req() == Some(req) {
            return msg;
        }
    }
}

/// What `wheel client ls` lists.
async fn client_ls(cli: &mut Ws, req: u64) -> Vec<wheel_proto::ClientInfo> {
    send(cli, ClientMsg::ClientLs { req: Some(req) }).await;
    let ServerMsg::Clients { clients, .. } = reply(cli, req).await else {
        panic!("no client list")
    };
    clients
}

/// A shot names any pane: wheeld asks the clients that render whatever their windows show, so a
/// pane in a space no window shows is shot, and no client's view moves for it.
#[tokio::test]
async fn a_pane_in_a_space_no_window_shows_is_shot_and_no_view_changes() {
    let dir = scratch("unshown");
    for space in ["a", "b"] {
        std::fs::create_dir_all(dir.join(space)).unwrap();
    }
    let (url, daemon) = start(&dir).await;
    let mut mac = renderer(&url).await;
    let mut cli = connect(&url).await;
    let mut ids = vec![];
    for (req, space) in [(20, "a"), (21, "b")] {
        let create = ClientMsg::SpaceCreate {
            req: Some(req),
            cwd: Some(dir.join(space).to_str().unwrap().into()),
            name: None,
            focus: false,
            background: false,
            pane: None,
            session: None,
        };
        send(&mut cli, create).await;
        let ServerMsg::Created { id, .. } = reply(&mut cli, req).await else {
            panic!("space {space} not created")
        };
        ids.push(id);
    }
    send(&mut cli, ClientMsg::Status { req: Some(22) }).await;
    let ServerMsg::Status { spaces, .. } = reply(&mut cli, 22).await else {
        panic!("no status")
    };
    let pane_of = |space: &str| {
        wheeld::spaces::first_pane(&spaces.iter().find(|s| s.id == space).unwrap().root).to_string()
    };
    let (pane_a, pane_b) = (pane_of(&ids[0]), pane_of(&ids[1]));

    // The Mac's one window shows space A.
    let view = ClientMsg::View {
        req: Some(23),
        window: "w1".into(),
        session: None,
        space: Some(ids[0].clone()),
        pane: Some(pane_a.clone()),
    };
    send(&mut mac, view).await;
    assert!(matches!(reply(&mut mac, 23).await, ServerMsg::Ok { .. }));
    let before = client_ls(&mut cli, 24).await;
    assert_eq!(
        before
            .iter()
            .flat_map(|c| &c.windows)
            .filter_map(|w| w.space.clone())
            .collect::<Vec<_>>(),
        [ids[0].clone()]
    );

    let out = dir.join("b.png");
    shot(&mut cli, &pane_b, out.to_str().unwrap()).await;
    let (id, pane) = render_request(&mut mac).await;
    assert_eq!(pane, pane_b, "the window showing A is asked for B's pane");
    assert_eq!(answer(&url, id, PNG).await, 204);
    assert_eq!(shot_reply(&mut cli).await, Ok(PNG.len() as u64));
    assert_eq!(std::fs::read(&out).unwrap(), PNG);
    assert_eq!(
        client_ls(&mut cli, 25).await,
        before,
        "the shot moved no client's view"
    );

    daemon.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_drawn_svg_is_a_png_file_the_client_reads_over_http() {
    let dir = scratch("svg");
    let (url, daemon) = start(&dir).await;
    let mut cli = connect(&url).await;
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="#c00"/></svg>"##;
    send(&mut cli, ClientMsg::SvgImage { req: Some(5), svg: svg.into(), scale: 2. }).await;
    let ServerMsg::Diagram { path: Some(path), width, height, error: None, .. } = reply(&mut cli, 5).await else {
        panic!("the svg was not drawn");
    };
    assert_eq!((width, height), (20., 10.));
    let addr = url.trim_start_matches("ws://").split('/').next().unwrap().parse().unwrap();
    let target = format!("/file?path={}", path.replace('/', "%2F"));
    let (status, _) = common::http(addr, "GET", &target, &format!("Authorization: Bearer {TOKEN}\r\n"), b"").await;
    assert_eq!(status, 200, "GET /file serves the drawing at {path}");
    assert!(std::fs::read(&path).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));

    daemon.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
