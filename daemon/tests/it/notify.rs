//! `notify` sends a toast to every connection attached now, the sender included, and keeps nothing
//! for one that attaches later.

use crate::common;

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use wheel_proto::{NoticeLevel, ServerMsg};

const TOKEN: &str = "notify-test-token";

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn next_toast(ws: &mut Ws) -> ServerMsg {
    loop {
        let frame = ws.next().await.unwrap().unwrap();
        let Message::Text(text) = frame else { continue };
        let msg: ServerMsg = serde_json::from_str(&text).unwrap();
        if matches!(msg, ServerMsg::Toast { .. } | ServerMsg::ToastClear { .. }) {
            return msg;
        }
    }
}

#[tokio::test]
async fn a_notify_reaches_every_attached_connection_and_a_clear_follows() {
    let dir = std::env::temp_dir().join(format!("wheel-notify-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = wheeld::AppState::new(
        "/dev/null".into(),
        TOKEN.into(),
        dir.clone(),
        env!("CARGO_BIN_EXE_wheeld").into(),
    );
    let serving = tokio::spawn(wheeld::serve(listener, state.clone()));
    let daemon = common::Daemon::new(serving, state);
    let url = format!("ws://{addr}/ws?token={TOKEN}");
    let (mut sender, _) = tokio_tungstenite::connect_async(url.clone()).await.unwrap();
    let (mut watcher, _) = tokio_tungstenite::connect_async(url.clone()).await.unwrap();

    sender
        .send(Message::Text(
            r#"{"op":"notify","req":1,"id":"n1","level":"error","text":"it broke","pane":"p4"}"#.into(),
        ))
        .await
        .unwrap();
    let want = ServerMsg::Toast {
        id: "n1".into(),
        level: NoticeLevel::Error,
        text: "it broke".into(),
        pane: Some("p4".into()),
        buttons: vec![],
    };
    assert_eq!(next_toast(&mut watcher).await, want);
    assert_eq!(next_toast(&mut sender).await, want);

    sender
        .send(Message::Text(r#"{"op":"notify_clear","req":2,"id":"n1"}"#.into()))
        .await
        .unwrap();
    assert_eq!(
        next_toast(&mut watcher).await,
        ServerMsg::ToastClear { id: "n1".into() }
    );

    // An empty text is refused under its req, and nothing is broadcast.
    sender
        .send(Message::Text(r#"{"op":"notify","req":3,"id":"n2","level":"notice","text":"  "}"#.into()))
        .await
        .unwrap();
    let refusal = loop {
        let frame = sender.next().await.unwrap().unwrap();
        let Message::Text(text) = frame else { continue };
        if let ServerMsg::Error { req, message, .. } = serde_json::from_str(&text).unwrap() {
            break (req, message);
        }
    };
    assert_eq!(refusal.0, Some(3));
    assert!(refusal.1.contains("1 to 4000 bytes"), "{}", refusal.1);

    // A clicked command button: `ok` when it succeeds, else its last line, and a process it
    // leaves in the background holds nothing up.
    // The process left behind writes `over` when it ends by itself, some 10 s on.
    let over = dir.join("over");
    let left = format!("(i=0; while [ $i -lt 100 ]; do sleep 0.1; i=$((i+1)); done; : > {}) & test $WHEEL_PANE = p4", over.display());
    for (req, command, want) in [
        (4, left.as_str(), None),
        (5, "echo first; echo boom >&2; exit 3", Some("boom")),
        (6, "false", Some("exit status: 1")),
    ] {
        let op = serde_json::json!({"op": "toast_run", "req": req, "label": "Go", "command": command, "pane": "p4"}).to_string();
        sender.send(Message::Text(op.into())).await.unwrap();
        let answer = loop {
            let frame = sender.next().await.unwrap().unwrap();
            let Message::Text(text) = frame else { continue };
            match serde_json::from_str(&text).unwrap() {
                ServerMsg::Ok { req: at } if at == req => break None,
                ServerMsg::Error { req: Some(at), message, .. } if at == req => break Some(message),
                _ => {}
            }
        };
        assert_eq!(answer.as_deref(), want, "{command}");
        // Only req 4 leaves a process behind; later commands would race its 10 s.
        if req == 4 {
            assert!(!over.exists(), "the answer waited for the process left behind: {command}");
        }
    }

    // A second press while the command runs, from another connection, starts nothing and gets the
    // same answer.
    let ran = dir.join("ran");
    let command = format!("echo x >> {}; sleep 1", ran.display());
    for (ws, req) in [(&mut sender, 8), (&mut watcher, 9)] {
        let op = serde_json::json!({"op": "toast_run", "req": req, "label": "Go", "command": command});
        ws.send(Message::Text(op.to_string().into())).await.unwrap();
    }
    for (ws, req) in [(&mut sender, 8), (&mut watcher, 9)] {
        loop {
            let frame = ws.next().await.unwrap().unwrap();
            let Message::Text(text) = frame else { continue };
            if matches!(serde_json::from_str(&text).unwrap(), ServerMsg::Ok { req: at } if at == req) {
                break;
            }
        }
    }
    assert_eq!(std::fs::read_to_string(&ran).unwrap(), "x\n", "one press ran the command");

    // A pane button with no pane is refused.
    sender
        .send(Message::Text(r#"{"op":"notify","req":7,"id":"n3","level":"notice","text":"x","buttons":[{"kind":"focus"}]}"#.into()))
        .await
        .unwrap();
    let refused = loop {
        let frame = sender.next().await.unwrap().unwrap();
        let Message::Text(text) = frame else { continue };
        if let ServerMsg::Error { req: Some(7), message, .. } = serde_json::from_str(&text).unwrap() {
            break message;
        }
    };
    assert!(refused.contains("need a pane"), "{refused}");

    // A connection made afterwards is told nothing: the daemon holds no toast.
    let (mut late, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let heard = tokio::time::timeout(Duration::from_millis(100), async {
        loop {
            let Some(Ok(Message::Text(text))) = late.next().await else { break false };
            if let Ok(ServerMsg::Toast { .. }) = serde_json::from_str(&text) {
                break true;
            }
        }
    })
    .await;
    assert!(!matches!(heard, Ok(true)), "a late connection was sent a toast");
    daemon.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
